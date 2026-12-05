//! Console authentication through the real API process with restricted PostgreSQL credentials.
#![cfg(all(feature = "diesel-backend", feature = "redis-cache"))]

#[allow(dead_code)]
#[path = "support/adapter_startup.rs"]
mod adapter_startup;
#[cfg(feature = "miniapp-distribution")]
#[path = "contract/dev_release_runtime.rs"]
mod dev_release_runtime;
#[cfg(feature = "miniapp-distribution")]
#[path = "support/manifest_fixture.rs"]
mod manifest_fixture;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;
#[cfg(all(
    feature = "miniapp-distribution",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
#[path = "contract/search_runtime_outage.rs"]
mod search_runtime_outage;

use std::{fs, net::TcpListener, path::Path, time::Duration};

use actix_web::{web, App, HttpRequest, HttpResponse, HttpServer};
use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use diesel::{
    connection::SimpleConnection,
    prelude::*,
    sql_types::{BigInt, Bool, Jsonb, Text, Uuid as SqlUuid},
};
use hmac::{Hmac, Mac};
use reqwest::StatusCode;
use serde_json::{json, Value};
use sha1::Sha1;
use uuid::Uuid;

const PASSWORD: &str = "fixture-console-password";

/// Executes the regular development bootstrap binary with no inherited environment.
async fn seed_consoles(url: &str, directory: &Path, mode: Option<&str>) -> std::process::Output {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_mp-server"));
    command
        .env_clear()
        .env("DATABASE_URL", url)
        .current_dir(directory)
        .args(["--env", "development", "seed", "console-demo"]);
    if let Some(mode) = mode {
        command.env("RUN_MODE", mode);
    }
    command.output().await.unwrap()
}

/// Reads only the public seed receipt, allowing startup log lines before it.
fn seed_receipt(output: std::process::Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    serde_json::from_str(stdout.lines().last().unwrap()).unwrap()
}

/// A successful password login on an MFA-required surface must enroll before reading menus.
async fn enroll_seeded_console(
    client: &reqwest::Client,
    origin: &str,
    surface: &str,
    access: &str,
) -> Value {
    let (status, menu) = get_console(client, origin, &format!("{surface}/menu/user"), access).await;
    assert_eq!(
        (status, menu["code"].as_u64()),
        (StatusCode::FORBIDDEN, Some(1103))
    );
    let enrollment = post(
        client,
        origin,
        &format!("{surface}/auth/mfa:enroll"),
        Some(access),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    let totp = enrollment_totp(enrollment["otpauth_uri"].as_str().unwrap(), 0);
    post(
        client,
        origin,
        &format!("{surface}/auth/mfa:verify"),
        Some(access),
        json!({"challenge_id":enrollment["challenge_id"],"totp":totp}),
        StatusCode::OK,
        0,
    )
    .await
}

/// Finds a menu by its frontend key in the API response.
fn seeded_menu<'a>(nodes: &'a Value, name: &str) -> Option<&'a Value> {
    nodes.as_array()?.iter().find_map(|node| {
        if node["name"] == name {
            Some(node)
        } else {
            seeded_menu(&node["children"], name)
        }
    })
}

/// Fixture accounts are installed atomically and can sign in through the actual guarded endpoints.
#[actix_web::test]
async fn development_seed_logs_in_all_surfaces_and_serves_the_current_menu_keys() {
    let owner_url = pg_test_db::fresh_database_url_with_runner("console_seeds");
    let mut owner = PgConnection::establish(&owner_url).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (first, second) = tokio::join!(
        seed_consoles(&owner_url, directory.path(), Some("development")),
        seed_consoles(&owner_url, directory.path(), Some("development")),
    );
    let receipt = seed_receipt(first);
    assert_eq!(receipt, seed_receipt(second));
    assert_eq!(receipt["installed_menu_rows"], 58);
    assert_eq!(
        receipt["developer_viewer_login"],
        "console-demo-dev-viewer@console-demo.demo.invalid"
    );
    assert_eq!(receipt["tenant_owner_login"], "console-demo-tenant-owner");
    assert_eq!(
        receipt["tenant_auditor_login"],
        "console-demo-tenant-auditor"
    );
    assert_eq!(
        receipt["operations_auditor_login"],
        "console-demo-ops-auditor"
    );

    let writer = format!("console_seed_{}", Uuid::new_v4().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {writer} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_identity_app, mp_audit_readonly TO {writer};"
        ))
        .unwrap();
    let mut runtime = reqwest::Url::parse(&owner_url).unwrap();
    runtime.set_username(&writer).unwrap();
    runtime.set_password(None).unwrap();
    let (mut server, captcha, client, origin) =
        running_console(runtime.as_str(), directory.path()).await;

    let developer = post(&client, &origin, "dev/auth/login", None,
        json!({"username":receipt["developer_login"],"password":"local_dev_only","captcha":"fixture-accepted"}),
        StatusCode::OK, 0).await;
    let token = developer["access_token"].as_str().unwrap();
    let (status, profile) = get_console(&client, &origin, "dev/user/info", token).await;
    assert_eq!(
        (status, profile["code"].as_u64()),
        (StatusCode::OK, Some(0))
    );
    assert_eq!(profile["data"]["orgs"][0]["my_role"], "owner");
    let developer = enroll_seeded_console(&client, &origin, "dev", token).await;
    let (status, menu) = get_console(
        &client,
        &origin,
        "dev/menu/user",
        developer["access_token"].as_str().unwrap(),
    )
    .await;
    assert_eq!((status, menu["code"].as_u64()), (StatusCode::OK, Some(0)));
    let apps = seeded_menu(&menu["data"], "apps").unwrap();
    assert_eq!(
        seeded_menu(&apps["children"], "apps_detail").unwrap()["path"],
        "/apps/detail/:app"
    );
    assert!(seeded_menu(&menu["data"], "login").is_none());

    let host = receipt["tenant_domain"].as_str().unwrap();
    let response = client
        .post(format!("{origin}/api/v1/tenant/auth/login"))
        .header("host", host)
        .json(&json!({"username":receipt["tenant_login"],"password":"local_dev_only"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let staff: Value = response.json().await.unwrap();
    assert_eq!(staff["code"], 0);
    let response = client
        .get(format!("{origin}/api/v1/tenant/menu/user"))
        .header("host", host)
        .bearer_auth(staff["data"]["access_token"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let tenant_menu: Value = response.json().await.unwrap();
    assert_eq!(tenant_menu["code"], 0);
    assert!(seeded_menu(&tenant_menu["data"], "reviews_detail").is_some());
    assert!(seeded_menu(&tenant_menu["data"], "settings").is_none());
    assert!(seeded_menu(&tenant_menu["data"], "review-templates").is_none());

    let operator = post(
        &client,
        &origin,
        "admin/auth/login",
        None,
        json!({"username":receipt["operations_login"],"password":"local_dev_only"}),
        StatusCode::OK,
        0,
    )
    .await;
    let operator = enroll_seeded_console(
        &client,
        &origin,
        "admin",
        operator["access_token"].as_str().unwrap(),
    )
    .await;
    let (status, menu) = get_console(
        &client,
        &origin,
        "admin/menu/user",
        operator["access_token"].as_str().unwrap(),
    )
    .await;
    assert_eq!((status, menu["code"].as_u64()), (StatusCode::OK, Some(0)));
    assert!(seeded_menu(&menu["data"], "access_roles").is_some());
    assert!(seeded_menu(&menu["data"], "tenants_detail").is_some());
    assert!(seeded_menu(&menu["data"], "search-ops").is_some());
    // Each token has already read its own menu. Check the other surfaces on the same API.
    for (source, session) in [
        ("dev", &developer),
        ("tenant", &staff["data"]),
        ("admin", &operator),
    ] {
        let token = session["access_token"].as_str().unwrap();
        for destination in ["dev", "tenant", "admin"] {
            if destination == source {
                continue;
            }
            let mut request = client
                .get(format!("{origin}/api/v1/{destination}/menu/user"))
                .bearer_auth(token);
            if destination == "tenant" {
                request = request.header("host", host);
            }
            let denied = request.send().await.unwrap();
            let status = denied.status();
            let body: Value = denied.json().await.unwrap();
            assert_eq!(
                (status, body["code"].as_u64()),
                (StatusCode::UNAUTHORIZED, Some(1102)),
                "{source} token on the {destination} surface"
            );
        }
    }
    assert_eq!(
        receipt,
        seed_receipt(seed_consoles(&owner_url, directory.path(), Some("development")).await)
    );
    let challenged = post(
        &client,
        &origin,
        "admin/auth/login",
        None,
        json!({"username":receipt["operations_login"],"password":"local_dev_only"}),
        StatusCode::UNAUTHORIZED,
        1104,
    )
    .await;
    assert!(challenged["challenge_id"].is_string());

    owner.batch_execute("DELETE FROM public.routers WHERE surface='dev' AND name='docs';
                         UPDATE public.routers SET path='/tenant-conflict' WHERE surface='admin' AND name='tenants';").unwrap();
    let conflict = seed_consoles(&owner_url, directory.path(), Some("development")).await;
    assert!(!conflict.status.success());
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("admin/tenants"));
    let after: Value = client
        .get(format!("{origin}/api/v1/dev/menu/user"))
        .bearer_auth(developer["access_token"].as_str().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after["code"], 0);
    assert!(
        seeded_menu(&after["data"], "docs").is_none(),
        "failed seed must roll back the inserted menu"
    );
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// A command-line development switch cannot enable the predictable fixture credentials elsewhere.
#[actix_web::test]
async fn console_seed_rejects_non_development_before_connecting() {
    let directory = tempfile::tempdir().unwrap();
    for mode in [None, Some("production"), Some("staging"), Some("test")] {
        let denied = seed_consoles("invalid-db-url", directory.path(), mode).await;
        assert!(!denied.status.success());
        assert!(String::from_utf8_lossy(&denied.stderr).contains("requires RUN_MODE=development"));
    }
}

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
    if path.ends_with("/auth/mfa:enroll") {
        // The debug binary computes ten Argon2id recovery hashes within this request.
        request = request.timeout(Duration::from_secs(15));
    }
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

/// Boots the shipping console binary against a restricted PostgreSQL login.
async fn running_console(
    database_url: &str,
    directory: &std::path::Path,
) -> (
    tokio::process::Child,
    actix_web::dev::ServerHandle,
    reqwest::Client,
    String,
) {
    let redis = std::env::var("MP_TEST_REDIS_URL").expect("disposable Redis fixture");
    let prefix = format!("console-runtime-{}", Uuid::new_v4().simple());
    running_console_with_cache(database_url, directory, &redis, &prefix).await
}

/// Boots a replica using an explicitly shared test cache.
async fn running_console_with_cache(
    database_url: &str,
    directory: &std::path::Path,
    redis: &str,
    redis_prefix: &str,
) -> (
    tokio::process::Child,
    actix_web::dev::ServerHandle,
    reqwest::Client,
    String,
) {
    running_console_with_settings(database_url, directory, redis, redis_prefix, &[]).await
}

/// Boots the same API with isolated fixture adapters for a runtime contract.
async fn running_console_with_settings(
    database_url: &str,
    directory: &Path,
    redis: &str,
    redis_prefix: &str,
    extra_settings: &[(&str, &str)],
) -> (
    tokio::process::Child,
    actix_web::dev::ServerHandle,
    reqwest::Client,
    String,
) {
    let key = directory.join("kms.key");
    fs::write(&key, [91; 32]).unwrap();
    let (captcha_url, captcha_server) = captcha_fixture();
    let captcha_handle = captcha_server.handle();
    actix_web::rt::spawn(captcha_server);
    let port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut settings = vec![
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
        ("REDIS_URL", redis),
        ("REDIS_KEY_PREFIX", redis_prefix),
        ("AUDIT_BACKEND", "db"),
    ];
    let cdn_envelope = directory.join("cdn.envelope");
    if cdn_envelope.is_file() {
        settings.extend([
            ("MANIFEST_CDN_BASE", "https://cdn.fixture.invalid/dist"),
            ("CDN_SIGN_KEY_REF", "console-fixture-cdn"),
            ("CDN_SIGN_KEY_ENVELOPE_FILE", cdn_envelope.to_str().unwrap()),
        ]);
    }
    settings.extend_from_slice(extra_settings);
    let mut server = adapter_startup::spawn_server(directory, database_url, port, &settings);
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
                fs::read_to_string(directory.join("stderr.log")).unwrap()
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
    (server, captcha_handle, client, origin)
}

/// Fetches an authenticated console resource without changing its envelope.
async fn get_console(
    client: &reqwest::Client,
    origin: &str,
    path: &str,
    token: &str,
) -> (StatusCode, Value) {
    let mut request = client
        .get(format!("{origin}/api/v1/{path}"))
        .bearer_auth(token);
    if path.starts_with("tenant/") {
        request = request.header("host", "console.invalid");
    }
    let response = request.send().await.unwrap();
    (response.status(), response.json().await.unwrap())
}

/// Gives this contract an isolated Redis connection it can disconnect without interrupting other tests.
async fn disconnectable_redis() -> (
    String,
    tokio_util::sync::CancellationToken,
    tokio::task::JoinHandle<()>,
) {
    use tokio::{
        io::copy_bidirectional,
        net::{TcpListener, TcpStream},
        task::JoinSet,
    };
    use tokio_util::sync::CancellationToken;

    let original = reqwest::Url::parse(&std::env::var("MP_TEST_REDIS_URL").unwrap()).unwrap();
    let upstream = (
        original.host_str().unwrap().to_owned(),
        original.port().unwrap_or(6379),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut redirect = original;
    redirect.set_host(Some("127.0.0.1")).unwrap();
    redirect
        .set_port(Some(listener.local_addr().unwrap().port()))
        .unwrap();
    let stop = CancellationToken::new();
    let exit = stop.clone();
    let handle = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                _ = exit.cancelled() => break,
                _ = connections.join_next(), if !connections.is_empty() => {},
                accepted = listener.accept() => {
                    let (mut downstream, _) = accepted.unwrap();
                    let upstream = upstream.clone();
                    connections.spawn(async move {
                        let Ok(mut redis) = TcpStream::connect(upstream).await else { return };
                        let _ = copy_bidirectional(&mut downstream, &mut redis).await;
                    });
                }
            }
        }
        connections.shutdown().await;
    });
    (redirect.to_string(), stop, handle)
}

/// A second API must observe an existing role row changed in place while Redis is disconnected.
#[actix_web::test]
async fn should_reload_policy_within_30s_when_redis_down() {
    let (database_url, mut db, tenant) = fixture();
    let login = reqwest::Url::parse(&database_url).unwrap();
    db.batch_execute(&format!(
        "GRANT mp_notify_app TO {};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:83','fixture_empty','{tenant}');",
        login.username(),
    )).unwrap();
    let (redis, disconnect, proxy) = disconnectable_redis().await;
    let prefix = format!("casbin-outage-{}", Uuid::new_v4().simple());
    let first_dir = tempfile::tempdir().unwrap();
    let second_dir = tempfile::tempdir().unwrap();
    let (mut first, first_captcha, client, first_origin) =
        running_console_with_cache(&database_url, first_dir.path(), &redis, &prefix).await;
    let (mut second, second_captcha, _, second_origin) =
        running_console_with_cache(&database_url, second_dir.path(), &redis, &prefix).await;
    let login = post(
        &client,
        &first_origin,
        "tenant/auth/login",
        None,
        json!({"username":"fixture-staff","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    let token = login["access_token"].as_str().unwrap();
    let (status, profile) = get_console(&client, &second_origin, "tenant/user/info", token).await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert!(!has_audit(&profile));
    let (status, denied) = get_console(&client, &second_origin, "tenant/inbox", token).await;
    assert_eq!(
        (status, denied["code"].as_u64()),
        (StatusCode::FORBIDDEN, Some(1103))
    );

    disconnect.cancel();
    proxy.await.unwrap();
    db.batch_execute(&format!(
        "UPDATE public.casbin_rule SET v1='tenant_auditor'
         WHERE ptype='g' AND v0='u:83' AND v1='fixture_empty' AND v2='{tenant}'"
    ))
    .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let (status, profile) =
                get_console(&client, &second_origin, "tenant/user/info", token).await;
            assert_eq!(status, StatusCode::OK, "{profile}");
            if has_audit(&profile) {
                let (status, inbox) =
                    get_console(&client, &second_origin, "tenant/inbox", token).await;
                assert_eq!(
                    (status, inbox["code"].as_u64()),
                    (StatusCode::OK, Some(0)),
                    "{inbox}"
                );
                break;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    })
    .await
    .expect("replica kept stale permissions beyond 30 seconds with Redis disconnected");
    first.kill().await.unwrap();
    second.kill().await.unwrap();
    first_captcha.stop(true).await;
    second_captcha.stop(true).await;
}

/// Checks the actual catalog method against the replica's current enforcer.
fn has_audit(profile: &Value) -> bool {
    profile["data"]["buttons"]
        .as_array()
        .is_some_and(|buttons| buttons.contains(&json!("tenant.audit.list")))
}

/// A committed grant is broadcast through Redis and becomes visible on another API within five seconds.
#[actix_web::test]
async fn should_broadcast_committed_policy_changes_with_redis() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};

    #[derive(QueryableByName)]
    struct TriggerGrant {
        #[diesel(sql_type = Bool)]
        can_execute: bool,
    }

    let (database_url, _, tenant) = fixture();
    let mut db = PgConnection::establish(&database_url).unwrap();
    let grant = diesel::sql_query(
        "SELECT has_function_privilege(current_user,
            'mp_identity.advance_casbin_policy_revision()', 'EXECUTE') AS can_execute",
    )
    .get_result::<TriggerGrant>(&mut db)
    .unwrap();
    assert!(
        !grant.can_execute,
        "runtime may only advance revisions via the existing triggers"
    );
    let redis = std::env::var("MP_TEST_REDIS_URL").unwrap();
    let prefix = format!("casbin-pubsub-{}", Uuid::new_v4().simple());
    let first_dir = tempfile::tempdir().unwrap();
    let second_dir = tempfile::tempdir().unwrap();
    let (mut first, first_captcha, client, first_origin) =
        running_console_with_cache(&database_url, first_dir.path(), &redis, &prefix).await;
    let (mut second, second_captcha, _, second_origin) =
        running_console_with_cache(&database_url, second_dir.path(), &redis, &prefix).await;
    let login = post(
        &client,
        &first_origin,
        "tenant/auth/login",
        None,
        json!({"username":"fixture-staff","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    let token = login["access_token"].as_str().unwrap();
    let (status, profile) = get_console(&client, &second_origin, "tenant/user/info", token).await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert!(!has_audit(&profile));
    let cache = CacheClient::open(
        &redis,
        CacheKeyspace::new("development", Some(&prefix)).unwrap(),
    )
    .unwrap();
    let mut observer = cache.subscribe("mp:casbin:reload").await.unwrap();

    db.batch_execute(&format!(
        "BEGIN;
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2)
         VALUES ('g','u:83','tenant_auditor','{tenant}');"
    ))
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(1500), observer.next_payload())
            .await
            .is_err(),
        "uncommitted policy was published"
    );
    let (_, profile) = get_console(&client, &second_origin, "tenant/user/info", token).await;
    assert!(!has_audit(&profile));
    db.batch_execute("COMMIT").unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        assert_eq!(
            observer.next_payload().await.unwrap().as_deref(),
            Some(&b"changed"[..])
        );
        loop {
            let (status, profile) =
                get_console(&client, &second_origin, "tenant/user/info", token).await;
            assert_eq!(status, StatusCode::OK, "{profile}");
            if has_audit(&profile) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the Redis broadcast or replica grant exceeded five seconds");

    db.batch_execute(&format!(
        "DELETE FROM public.casbin_rule WHERE ptype='g' AND v0='u:83' AND v1='tenant_auditor' AND v2='{tenant}'"
    )).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let (status, profile) =
                get_console(&client, &second_origin, "tenant/user/info", token).await;
            assert_eq!(status, StatusCode::OK, "{profile}");
            if !has_audit(&profile) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("replica kept the deleted role");
    first.kill().await.unwrap();
    second.kill().await.unwrap();
    first_captcha.stop(true).await;
    second_captcha.stop(true).await;
}

/// Filters reviewer navigation on the actual surface, tenant and method policy.
#[actix_web::test]
async fn should_hide_settings_menu_for_tenant_reviewer() {
    let (database_url, mut db, tenant) = fixture();
    let rival = Uuid::now_v7();
    db.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES ('{rival}','Rival','rival.invalid');
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:83','tenant_reviewer','{tenant}');
         INSERT INTO public.routers (tenant_id,surface,parent_id,path,name,title,permission_code) VALUES
           ('{tenant}','tenant',0,'/settings','Settings','Settings','tenant.settings.update'),
           ('{tenant}','tenant',0,'/review-center','Reviews','Reviews','tenant.reviews.list'),
           ('{tenant}','dev',0,'/dev-only','DevOnly','DevOnly','tenant.reviews.list'),
           ('{rival}','tenant',0,'/rival-review','RivalReview','RivalReview','tenant.reviews.list'),
           ('{tenant}','tenant',0,'/wrong-code','WrongCode','WrongCode','dev.apps.list'),
           (NULL,'tenant',0,'/global-audit','Audit','Audit','tenant.audit.list'),
           ('{tenant}','tenant',0,'/unbound','Unbound','Unbound',NULL);
         INSERT INTO public.routers (id,tenant_id,surface,parent_id,path,name,title,permission_code) VALUES
           (9101,'{tenant}','tenant',0,'/review-group','ReviewGroup','ReviewGroup',NULL),
           (9102,'{tenant}','tenant',9101,'open','OpenReviews','OpenReviews','tenant.reviews.list'),
           (9103,'{tenant}','tenant',9101,'settings','NestedSettings','NestedSettings','tenant.settings.update');
         INSERT INTO mp_saas.tenant_i18n_override (tenant_id,locale,key,value)
           VALUES ('{tenant}','en-US','title','First');"
    ))
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let login = post(
        &client,
        &origin,
        "tenant/auth/login",
        None,
        json!({"username":"fixture-staff","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    let token = login["access_token"].as_str().unwrap();
    let (status, body) = get_console(&client, &origin, "tenant/menu/user", token).await;
    assert_eq!(
        (status, body["code"].as_u64()),
        (StatusCode::OK, Some(0)),
        "{body}"
    );
    let routes: Vec<_> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["path"].as_str().unwrap())
        .collect();
    assert_eq!(routes, ["/review-center", "/global-audit", "/review-group"]);
    assert_eq!(body["data"][2]["children"].as_array().unwrap().len(), 1);
    assert_eq!(
        body["data"][2]["children"][0]["permission_code"],
        "tenant.reviews.list"
    );

    let (status, profile) = get_console(&client, &origin, "tenant/user/info", token).await;
    assert_eq!(
        (status, profile["code"].as_u64()),
        (StatusCode::OK, Some(0)),
        "{profile}"
    );
    assert_eq!(profile["data"]["username"], "fixture-staff");
    assert_eq!(profile["data"]["roles"], json!(["tenant_reviewer"]));
    let buttons = profile["data"]["buttons"].as_array().unwrap();
    assert!(buttons.contains(&json!("tenant.reviews.decide")));
    assert!(!buttons.contains(&json!("tenant.settings.update")));
    let etag = profile["data"]["i18n_override_etag"].as_str().unwrap();
    db.batch_execute(&format!(
        "UPDATE mp_saas.tenant_i18n_override SET value='Second' WHERE tenant_id='{tenant}';"
    ))
    .unwrap();
    let (_, refreshed) = get_console(&client, &origin, "tenant/user/info", token).await;
    assert_ne!(refreshed["data"]["i18n_override_etag"], etag);
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Tenant staff only receive the allowed display keys for the requested language and signed tenant.
#[actix_web::test]
async fn tenant_locale_overrides_read_is_scoped() {
    let (database_url, mut db, tenant) = fixture();
    let rival = Uuid::now_v7();
    db.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES ('{rival}','Rival','rival.invalid');
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:83','tenant_auditor','{tenant}');
         INSERT INTO mp_saas.tenant_i18n_override (tenant_id,locale,key,value) VALUES
           ('{tenant}','en-US','page.login.common.signIn','Console sign-in'),
           ('{tenant}','en-US','labels.version_state.dev','Work in progress'),
           ('{tenant}','en-US','error.general','Unapproved replacement'),
           ('{tenant}','ja-JP','page.login.common.signIn','ログイン'),
           ('{rival}','en-US','page.home.todo','Rival value');"
    ))
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let login = post(
        &client,
        &origin,
        "tenant/auth/login",
        None,
        json!({"username":"fixture-staff","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    let token = login["access_token"].as_str().unwrap();
    let (_, profile) = get_console(&client, &origin, "tenant/user/info", token).await;
    let etag = profile["data"]["i18n_override_etag"].as_str().unwrap();

    let (status, overrides) =
        get_console(&client, &origin, "tenant/i18n?locale=en-US", token).await;
    assert_eq!(
        (status, overrides["code"].as_u64()),
        (StatusCode::OK, Some(0)),
        "{overrides}"
    );
    assert_eq!(
        overrides["data"],
        json!({"locale":"en-US", "etag":etag, "messages":{
            "page.login.common.signIn":"Console sign-in", "labels.version_state.dev":"Work in progress"
        }})
    );

    db.batch_execute(&format!(
        "DELETE FROM mp_saas.tenant_i18n_override
         WHERE tenant_id='{tenant}' AND locale='en-US' AND starts_with(key,'page.');"
    ))
    .unwrap();
    let (_, refreshed) = get_console(&client, &origin, "tenant/i18n?locale=ja-JP", token).await;
    assert_eq!(
        refreshed["data"]["messages"],
        json!({"page.login.common.signIn":"ログイン"})
    );
    assert_ne!(refreshed["data"]["etag"], etag);

    let (status, invalid) = get_console(&client, &origin, "tenant/i18n?locale=zz-ZZ", token).await;
    assert_eq!(
        (status, invalid["code"].as_u64()),
        (StatusCode::BAD_REQUEST, Some(1001))
    );
    let (status, denied) = get_console(&client, &origin, "admin/i18n?locale=en-US", token).await;
    assert_eq!(
        (status, denied["code"].as_u64()),
        (StatusCode::UNAUTHORIZED, Some(1102))
    );

    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Branding resolves only an active console domain through the production PostgreSQL projection.
#[actix_web::test]
async fn public_branding_uses_only_active_console_domains() {
    let (database_url, mut db, tenant) = fixture();
    db.batch_execute(&format!(
        "INSERT INTO mp_saas.tenant_plan (name, branding, auth_tier, max_locales) VALUES
            ('Branding fixture', true, 'enterprise', 3);
         UPDATE public.tenants SET default_locale='ja-JP', locales=ARRAY['zh-CN','ja-JP','en-US'],
            plan_id=(SELECT id FROM mp_saas.tenant_plan WHERE name='Branding fixture') WHERE id='{tenant}';
         INSERT INTO mp_saas.tenant_settings (tenant_id, branding) VALUES
            ('{tenant}', '{{\"app_name\":\"Acme\",\"primary_color\":\"#0a7cff\"}}')
            ON CONFLICT (tenant_id) DO UPDATE SET branding=EXCLUDED.branding;
         INSERT INTO mp_saas.tenant_domain (tenant_id,kind,domain,state,verify_token) VALUES
            ('{tenant}','console','unverified.invalid','verified','fixture-proof'),
            ('{tenant}','auth_issuer','signin.invalid','active','fixture-proof');"
    ))
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let response = client
        .get(format!(
            "{origin}/api/v1/public/tenant-branding?domain=console.invalid"
        ))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let cache = response.headers().get("cache-control").cloned();
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        (status, body["code"].as_u64()),
        (StatusCode::OK, Some(0)),
        "{body}"
    );
    assert_eq!(cache.unwrap(), "no-store");
    assert_eq!(body["data"]["name"], "Acme");
    assert_eq!(body["data"]["primary_color"], "#0a7cff");
    assert_eq!(body["data"]["locales"], json!(["ja-JP", "zh-CN", "en-US"]));
    assert_eq!(body["data"]["auth_issuer"], "https://signin.invalid");

    for domain in ["unverified.invalid", "signin.invalid", "missing.invalid"] {
        let response = client
            .get(format!("{origin}/api/v1/public/tenant-branding"))
            .query(&[("domain", domain)])
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let error: Value = response.json().await.unwrap();
        assert_eq!(error["code"], 1300);
    }
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// The process serves both console searches even when the external index is disabled.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn console_search_uses_postgres_and_keeps_the_authenticated_scope() {
    use mp_kernel::ids::PublicIdKind;

    let (database_url, mut db, tenant) = fixture();
    let runtime = reqwest::Url::parse(&database_url).unwrap();
    let writer = runtime.username();
    let rival = Uuid::new_v4();
    let own_org = Uuid::new_v4();
    let other_org = Uuid::new_v4();
    let rival_org = Uuid::new_v4();
    let own_org_ref = PublicIdKind::DeveloperOrg.encode(own_org.as_u128());
    let other_org_ref = PublicIdKind::DeveloperOrg.encode(other_org.as_u128());
    let rival_org_ref = PublicIdKind::DeveloperOrg.encode(rival_org.as_u128());
    let app_id = PublicIdKind::MiniApp.encode(1);
    let other_app = PublicIdKind::MiniApp.encode(2);
    let rival_app = PublicIdKind::MiniApp.encode(3);
    db.batch_execute(&format!(
        "GRANT mp_developer_app, mp_miniapp_app, mp_release_app TO {writer};
         INSERT INTO public.tenants (id,name,domain) VALUES ('{rival}','Rival','search-rival.invalid');
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES
            ('g','u:81','developer_account','{tenant}'), ('g','u:83','tenant_auditor','{tenant}');
         INSERT INTO mp_developer.developer_org(id,tenant_id,org_ref,name,owner_user_id,state) VALUES
            ('{own_org}','{tenant}','{own_org_ref}','Weather own organization',81,'active'),
            ('{other_org}','{tenant}','{other_org_ref}','Weather other organization',83,'active'),
            ('{rival_org}','{rival}','{rival_org_ref}','Weather rival organization',83,'active');
         INSERT INTO mp_developer.developer_member(org_id,user_id,role,state) VALUES ('{own_org}',81,'viewer','active');
         INSERT INTO mp_miniapp.miniapp(tenant_id,org_id,app_id,name,description) VALUES
            ('{tenant}','{own_org}','{app_id}','Weather cartography','private fixture data'),
            ('{tenant}','{other_org}','{other_app}','Weather station',NULL),
            ('{rival}','{rival_org}','{rival_app}','Weather radar',NULL);
         INSERT INTO mp_miniapp.package_artifact
             (tenant_id,miniapp_id,storage_key,sha256,size_bytes,main_size_bytes,file_count,app_config,pages,uploaded_by)
         SELECT tenant_id,id,app_id,decode(repeat('ab',32),'hex'),100,100,1,'{{}}','{{}}',81 FROM mp_miniapp.miniapp;
         INSERT INTO mp_miniapp.miniapp_version(tenant_id,miniapp_id,package_id,version_name,submitted_by)
         SELECT tenant_id,miniapp_id,id,'Weather 100% draft',81 FROM mp_miniapp.package_artifact;
         INSERT INTO mp_release.release(tenant_id,miniapp_id,version_id,version_code,slot,created_by)
         SELECT v.tenant_id,v.miniapp_id,v.id,1043,'stable',81 FROM mp_miniapp.miniapp_version v
         JOIN mp_miniapp.miniapp a ON a.id=v.miniapp_id WHERE a.app_id='{other_app}';"
    )).unwrap();

    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let developer = post(
        &client,
        &origin,
        "dev/auth/login",
        None,
        json!({"username":"dev@fixture.invalid","password":PASSWORD,"captcha":"fixture-accepted"}),
        StatusCode::OK,
        0,
    )
    .await;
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
    for (surface, session, mut expected) in [
        ("dev", &developer, vec![app_id.clone()]),
        ("tenant", &staff, vec![app_id.clone(), other_app.clone()]),
    ] {
        let (status, body) = get_console(
            &client,
            &origin,
            &format!("{surface}/search?q=+Weather+&type=apps&page_size=50"),
            session["access_token"].as_str().unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{surface} {body}");
        assert_eq!(body["code"], 0);
        assert_eq!(body["data"]["fallback"], true);
        assert_eq!(body["pagination"]["page_size"], 20);
        assert_eq!(body["pagination"]["total"], expected.len());
        let mut actual: Vec<_> = body["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                assert_eq!(item["kind"], "app");
                assert_eq!(
                    item["highlight"][0],
                    json!({"matched":true,"text":"Weather"})
                );
                assert!(item.get("description").is_none());
                assert!(item.get("org_id").is_none());
                item["app_id"].as_str().unwrap().to_owned()
            })
            .collect();
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected);

        let (status, body) = get_console(
            &client,
            &origin,
            &format!("{surface}/search?q=%25&type=versions&page_size=50"),
            session["access_token"].as_str().unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{surface} {body}");
        assert_eq!(body["data"]["fallback"], true);
        assert_eq!(body["pagination"]["page_size"], 20);
        let mut versions: Vec<_> = body["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                assert_eq!(item["kind"], "version");
                assert!(PublicIdKind::Version
                    .decode(item["version_id"].as_str().unwrap())
                    .is_some());
                let app = item["app_id"].as_str().unwrap().to_owned();
                let code = if app == app_id {
                    Value::Null
                } else {
                    json!(1043)
                };
                assert_eq!(item.get("version_code"), Some(&code));
                app
            })
            .collect();
        versions.sort();
        assert_eq!(versions, expected);
    }
    let (status, organizations) = get_console(
        &client,
        &origin,
        "tenant/search?q=Weather&type=orgs&page_size=1&page=2",
        staff["access_token"].as_str().unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{organizations}");
    assert_eq!(organizations["pagination"]["total"], 2);
    assert_eq!(organizations["pagination"]["page"], 2);
    assert_eq!(organizations["data"]["items"].as_array().unwrap().len(), 1);
    let organization = organizations["data"]["items"][0]["org_id"]
        .as_str()
        .unwrap();
    assert!([own_org_ref.as_str(), other_org_ref.as_str()].contains(&organization));
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Developer profile retains per-organization roles and excludes other tenants and inactive memberships.
#[actix_web::test]
async fn developer_user_info_keeps_roles_per_org() {
    let (database_url, mut db, tenant) = fixture();
    let rival = Uuid::now_v7();
    db.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES ('{rival}','Rival','rival.invalid');
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:81','developer_account','{tenant}');
         INSERT INTO public.routers (tenant_id,surface,parent_id,path,name,title,permission_code) VALUES
           ('{tenant}','dev',0,'/dev-apps','DevApps','Apps','dev.apps.list'),
           ('{tenant}','dev',0,'/dev-wrong','DevWrong','Wrong surface','tenant.reviews.list');
         INSERT INTO mp_developer.developer_org (tenant_id,org_ref,name,owner_user_id,state) VALUES
           ('{tenant}','org_owned','Owned',81,'active'),
           ('{tenant}','org_viewed','Viewed',83,'active'),
           ('{tenant}','org_suspended','Suspended',83,'suspended'),
           ('{tenant}','org_removed','Removed',83,'active'),
           ('{rival}','org_rival','Rival',83,'active');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role,state)
         SELECT id,81,CASE WHEN org_ref='org_owned' THEN 'owner' ELSE 'viewer' END,
            CASE WHEN org_ref='org_removed' THEN 'removed' ELSE 'active' END
         FROM mp_developer.developer_org
         WHERE org_ref IN ('org_owned','org_viewed','org_suspended','org_removed','org_rival');"
    ))
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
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
    let token = login["access_token"].as_str().unwrap();
    let (status, body) = get_console(&client, &origin, "dev/user/info", token).await;
    assert_eq!(
        (status, body["code"].as_u64()),
        (StatusCode::OK, Some(0)),
        "{body}"
    );
    assert_eq!(body["data"]["roles"], json!(["developer_account"]));
    assert_eq!(
        body["data"]["orgs"],
        json!([
            {"org_ref":"org_owned","name":"Owned","my_role":"owner"},
            {"org_ref":"org_viewed","name":"Viewed","my_role":"viewer"}
        ])
    );
    let buttons = body["data"]["buttons"].as_array().unwrap();
    let expected = mp_contract::ALL_METHOD_IDS
        .iter()
        .filter(|id| id.starts_with("dev."))
        .count();
    assert_eq!(buttons.len(), expected);
    assert!(buttons.contains(&json!("dev.apps.delete")));
    let (status, body) = get_console(&client, &origin, "dev/menu/user", token).await;
    assert_eq!(
        (status, body["code"].as_u64()),
        (StatusCode::FORBIDDEN, Some(1103))
    );
    let enrollment = post(
        &client,
        &origin,
        "dev/auth/mfa:enroll",
        Some(token),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    let verified = post(
        &client,
        &origin,
        "dev/auth/mfa:verify",
        Some(token),
        json!({"challenge_id":enrollment["challenge_id"],
               "totp":enrollment_totp(enrollment["otpauth_uri"].as_str().unwrap(), 0)}),
        StatusCode::OK,
        0,
    )
    .await;
    let token = verified["access_token"].as_str().unwrap();
    let (status, menu) = get_console(&client, &origin, "dev/menu/user", token).await;
    assert_eq!(
        (status, menu["code"].as_u64()),
        (StatusCode::OK, Some(0)),
        "{menu}"
    );
    assert_eq!(menu["data"].as_array().unwrap().len(), 1);
    assert_eq!(menu["data"][0]["permission_code"], "dev.apps.list");
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Successful HTTP logins commit private analytics with their sessions and audit rows.
#[actix_web::test]
async fn should_commit_console_login_analytics_with_the_session() {
    #[derive(QueryableByName)]
    struct LoginEvent {
        #[diesel(sql_type = Jsonb)]
        payload: Value,
    }
    #[derive(QueryableByName)]
    struct SessionCount {
        #[diesel(sql_type = BigInt)]
        count: i64,
    }

    let (database_url, mut owner, tenant) = fixture();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let events = |conn: &mut PgConnection| {
        diesel::sql_query(
            "SELECT payload FROM mp_analytics.analytics_outbox
             WHERE tenant_id=$1 AND event='ConsoleLogin' ORDER BY id",
        )
        .bind::<SqlUuid, _>(tenant)
        .load::<LoginEvent>(conn)
        .unwrap()
    };
    let sessions = |conn: &mut PgConnection| {
        diesel::sql_query(
            "SELECT count(*) AS count FROM mp_identity.console_session
             WHERE tenant_id=$1 AND user_id=81 AND audience='mp-dev'",
        )
        .bind::<SqlUuid, _>(tenant)
        .get_result::<SessionCount>(conn)
        .unwrap()
        .count
    };
    post(
        &client,
        &origin,
        "dev/auth/login",
        None,
        json!({"username":"dev@fixture.invalid","password":"wrong"}),
        StatusCode::UNAUTHORIZED,
        1100,
    )
    .await;
    assert!(
        events(&mut owner).is_empty(),
        "a failed login emitted analytics"
    );

    let credentials = json!({"username":"dev@fixture.invalid","password":PASSWORD});
    let login = post(
        &client,
        &origin,
        "dev/auth/login",
        None,
        credentials.clone(),
        StatusCode::OK,
        0,
    )
    .await;
    let initial = events(&mut owner);
    assert_eq!(
        initial.len(),
        1,
        "the login and its analytics must commit together"
    );
    assert_eq!(sessions(&mut owner), 1);
    let payload = &initial[0].payload;
    assert_eq!(payload.as_object().unwrap().len(), 2);
    assert_eq!(payload["aud"], "mp-dev");
    let hash = payload["uid_hash"].as_str().unwrap();
    assert_eq!(hex::decode(hash).unwrap().len(), 32);
    assert!(!payload.to_string().contains(PASSWORD));
    assert!(!payload
        .to_string()
        .contains(login["access_token"].as_str().unwrap()));
    assert!(!payload
        .to_string()
        .contains(login["refresh_token"].as_str().unwrap()));

    owner.batch_execute(
        "CREATE FUNCTION mp_analytics.fail_console_login_fixture() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'fixture rejects login outbox'; END $$;
         CREATE TRIGGER fail_console_login_fixture BEFORE INSERT ON mp_analytics.analytics_outbox
         FOR EACH ROW WHEN (NEW.event='ConsoleLogin') EXECUTE FUNCTION mp_analytics.fail_console_login_fixture();"
    ).unwrap();
    post(
        &client,
        &origin,
        "dev/auth/login",
        None,
        credentials.clone(),
        StatusCode::SERVICE_UNAVAILABLE,
        1003,
    )
    .await;
    assert_eq!(events(&mut owner).len(), 1);
    assert_eq!(sessions(&mut owner), 1);
    assert_eq!(
        audit_count(&mut owner, tenant, "dev", "81", "auth.login", 0),
        1
    );
    owner
        .batch_execute("DROP TRIGGER fail_console_login_fixture ON mp_analytics.analytics_outbox")
        .unwrap();
    post(
        &client,
        &origin,
        "dev/auth/login",
        None,
        credentials,
        StatusCode::OK,
        0,
    )
    .await;
    let retried = events(&mut owner);
    assert_eq!(retried.len(), 2);
    assert_eq!(sessions(&mut owner), 2);
    assert_eq!(retried[1].payload, *payload);
    assert_eq!(
        audit_count(&mut owner, tenant, "dev", "81", "auth.login", 0),
        2
    );
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Verifies the authentication adapters and persisted sessions through the shipping binary.
#[actix_web::test]
async fn console_runtime_mounts_login_refresh_mfa_and_revokes_bearer() {
    let (database_url, mut audit_db, tenant) = fixture();
    audit_db.batch_execute(
        "INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:82','platform_auditor','*');
         INSERT INTO public.routers (surface,parent_id,path,name,title,permission_code) VALUES
           ('admin',0,'/ops-audit','OpsAudit','OpsAudit','admin.audit.list'),
           ('admin',0,'/ops-settings','OpsSettings','OpsSettings','admin.tenants.get');",
    ).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha_handle, client, origin) =
        running_console(&database_url, directory.path()).await;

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
        json!({"request_id":Uuid::new_v4()}),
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
        json!({"challenge_id":enrollment["challenge_id"], "totp":code, "request_id":Uuid::new_v4()}),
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
        json!({"challenge_id":challenge["challenge_id"],"recovery_code":enrollment["recovery_codes"][0],"request_id":Uuid::new_v4()}),
        StatusCode::OK, 0,
    ).await;
    assert!(new_ops["refresh_token"]
        .as_str()
        .unwrap()
        .starts_with("mpcr_"));
    let ops_token = new_ops["access_token"].as_str().unwrap();
    let (status, menu) = get_console(&client, &origin, "admin/menu/user", ops_token).await;
    assert_eq!((status, menu["code"].as_u64()), (StatusCode::OK, Some(0)));
    assert_eq!(menu["data"].as_array().unwrap().len(), 1);
    assert_eq!(menu["data"][0]["permission_code"], "admin.audit.list");
    let response = client
        .get(format!("{origin}/api/v1/admin/user/info"))
        .bearer_auth(ops_token)
        .header("X-Tenant-Id", tenant.to_string())
        .send()
        .await
        .unwrap();
    let status = response.status();
    let profile: Value = response.json().await.unwrap();
    assert_eq!(
        (status, profile["code"].as_u64()),
        (StatusCode::OK, Some(0)),
        "{profile}"
    );
    assert_eq!(profile["data"]["username"], "fixture-ops");
    assert_eq!(profile["data"]["roles"], json!(["platform_auditor"]));
    assert!(profile["data"]["buttons"]
        .as_array()
        .unwrap()
        .contains(&json!("admin.audit.list")));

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

/// Uses a real tenant reviewer session to verify concurrent verdicts and their replay.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_submit_and_replay_one_verdict_when_tenant_reviewer_requests_concurrent_decisions() {
    let (database_url, mut db, tenant) = fixture();
    let [org, app, package, version, review] = std::array::from_fn(|_| Uuid::now_v7());
    let runtime_url = reqwest::Url::parse(&database_url).unwrap();
    let login_role = runtime_url.username();
    db.batch_execute(&format!(
        "GRANT mp_review_app,mp_miniapp_app TO {login_role};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:83','tenant_reviewer','{tenant}');
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state)
           VALUES ('{org}','{tenant}','org_review','Review',81,'active');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name)
           VALUES ('{app}','{tenant}','{org}','mp_app_review_runtime','Review');
         INSERT INTO mp_miniapp.package_artifact
           (id,tenant_id,miniapp_id,storage_key,sha256,size_bytes,main_size_bytes,file_count,app_config,pages,uploaded_by)
           VALUES ('{package}','{tenant}','{app}','fixture/package',decode(repeat('00',32),'hex'),
                   1,1,1,'{{}}',ARRAY['index'],81);
         INSERT INTO mp_miniapp.miniapp_version (id,tenant_id,miniapp_id,version_name,package_id,state,submitted_by)
           VALUES ('{version}','{tenant}','{app}','1.0.0','{package}','tenant_review',81);
         INSERT INTO mp_review.review (id,tenant_id,version_id,stage,state,claimed_by,claimed_at,checklist,due_at,revision)
           VALUES ('{review}','{tenant}','{version}','tenant','claimed',83,now(),
             '{{\"__mode\":\"tenant_only\",\"items\":[{{\"key\":\"privacy_policy\",\"required\":true,\"kind\":\"bool\",\"value\":null}}]}}',
             now()+interval '1 day',4);"
    )).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let credentials = post(
        &client,
        &origin,
        "tenant/auth/login",
        None,
        json!({"username":"fixture-staff","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    let token = credentials["access_token"].as_str().unwrap();
    let body =
        json!({"decision":"approve","checklist":{"privacy_policy":true},"expected_revision":4});
    let url = format!("{origin}/api/v1/tenant/reviews/{review}:decide");
    let send = |key: Uuid| {
        let request = client
            .post(&url)
            .header("host", "console.invalid")
            .header("x-request-id", key.to_string())
            .bearer_auth(token)
            .json(&body);
        async move {
            let response = request.send().await.unwrap();
            let status = response.status();
            let replay = response
                .headers()
                .get("x-idempotent-replay")
                .is_some_and(|value| value == "true");
            (status, response.json::<Value>().await.unwrap(), replay)
        }
    };
    let first_key = Uuid::now_v7();
    let second_key = Uuid::now_v7();
    let (first, second) = tokio::join!(send(first_key), send(second_key));
    let (won_key, won, lost) = if first.0 == StatusCode::OK {
        (first_key, first, second)
    } else {
        (second_key, second, first)
    };
    assert_eq!(
        (won.0, won.1["code"].as_u64(), won.2),
        (StatusCode::OK, Some(0), false),
        "{won:?} {lost:?}"
    );
    assert_eq!(
        (lost.0, lost.1["code"].as_u64(), lost.2),
        (StatusCode::CONFLICT, Some(3901), false),
        "{lost:?}"
    );
    assert_eq!(lost.1["details"]["current_revision"], 5);
    assert_eq!(won.1["data"]["revision"], 5);
    assert_eq!(won.1["data"]["version_state"], "approved");
    assert_eq!(send(won_key).await, (StatusCode::OK, won.1.clone(), true));
    #[derive(QueryableByName)]
    struct Counts {
        #[diesel(sql_type = BigInt)]
        approvals: i64,
        #[diesel(sql_type = BigInt)]
        versions: i64,
        #[diesel(sql_type = BigInt)]
        audit: i64,
        #[diesel(sql_type = BigInt)]
        idempotency: i64,
    }
    let counts = diesel::sql_query(
        "SELECT (SELECT count(*) FROM mp_review.review WHERE tenant_id=$1 AND id=$2
                    AND state='approved' AND revision=5 AND decided_by=83) AS approvals,
                (SELECT count(*) FROM mp_miniapp.miniapp_version WHERE tenant_id=$1 AND id=$3
                    AND state='approved' AND revision=2) AS versions,
                (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND action='tenant.reviews.decide'
                    AND request_id=$4 AND resource_ref=$2::uuid::text) AS audit,
                (SELECT count(*) FROM mp_platform.idempotency_key WHERE tenant_id=$1 AND surface='tenant'
                    AND principal='u:83' AND request_id=$4 AND status_code=200 AND response=$6)
                - (SELECT count(*) FROM mp_platform.idempotency_key WHERE tenant_id=$1 AND surface='tenant'
                    AND principal='u:83' AND request_id=$5) AS idempotency",
    )
    .bind::<SqlUuid,_>(tenant).bind::<SqlUuid,_>(review).bind::<SqlUuid,_>(version)
    .bind::<SqlUuid,_>(won_key)
    .bind::<SqlUuid,_>(if won_key==first_key { second_key } else { first_key })
    .bind::<Jsonb,_>(&won.1).get_result::<Counts>(&mut db).unwrap();
    assert_eq!(
        (
            counts.approvals,
            counts.versions,
            counts.audit,
            counts.idempotency
        ),
        (1, 1, 1, 1)
    );
    db.batch_execute(&format!(
        "UPDATE mp_review.review SET claimed_by=81 WHERE id='{review}'"
    ))
    .unwrap();
    let lost_access = send(won_key).await;
    assert_eq!(
        (lost_access.0, lost_access.1["code"].as_u64(), lost_access.2),
        (StatusCode::CONFLICT, Some(3204), false)
    );
    assert!(lost_access.1.get("details").is_none());
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Sends a real developer PATCH and records the replay header alongside the envelope.
#[cfg(feature = "miniapp-distribution")]
async fn patch_metadata(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    key: Uuid,
    payload: &Value,
) -> (StatusCode, Value, bool) {
    let response = client
        .patch(url)
        .bearer_auth(token)
        .header("x-request-id", key.to_string())
        .json(payload)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let replay = response
        .headers()
        .get("x-idempotent-replay")
        .is_some_and(|value| value == "true");
    (status, response.json().await.unwrap(), replay)
}

/// Verifies developer metadata, protected replays and rollback through the serving process.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_commit_app_metadata_and_its_side_effects_when_editor_patches_app() {
    let (database_url, mut db, tenant) = fixture();
    let org = Uuid::now_v7();
    let app = Uuid::now_v7();
    let app_ref = mp_kernel::ids::PublicIdKind::MiniApp.encode(app.as_u128());
    let role_url = reqwest::Url::parse(&database_url).unwrap();
    let writer = role_url.username();
    db.batch_execute(&format!(
        "GRANT mp_miniapp_app TO {writer};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:81','developer_account','{tenant}');
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state)
           VALUES ('{org}','{tenant}','org_metadata','Metadata',81,'active');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role)
           VALUES ('{org}',81,'editor');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,revision)
           VALUES ('{app}','{tenant}','{org}','{app_ref}','Original',4);"
    ))
    .unwrap();

    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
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
    let restricted = login["access_token"].as_str().unwrap();
    let enrollment = post(
        &client,
        &origin,
        "dev/auth/mfa:enroll",
        Some(restricted),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    let authenticated = post(
        &client,
        &origin,
        "dev/auth/mfa:verify",
        Some(restricted),
        json!({"challenge_id":enrollment["challenge_id"],
               "totp":enrollment_totp(enrollment["otpauth_uri"].as_str().unwrap(), 0)}),
        StatusCode::OK,
        0,
    )
    .await;
    let token = authenticated["access_token"].as_str().unwrap();
    let key = Uuid::now_v7();
    let url = format!("{origin}/api/v1/dev/apps/{app_ref}");
    let payload = json!({"expected_revision":4,"name":"Updated"});
    let (status, body, replay) = patch_metadata(&client, &url, token, key, &payload).await;
    assert_eq!(
        (status, body["code"].as_u64()),
        (StatusCode::OK, Some(0)),
        "{body}"
    );
    assert_eq!(
        body["data"],
        json!({"app_id":app_ref,"name":"Updated","revision":5})
    );
    assert!(!replay);
    assert_eq!(
        patch_metadata(&client, &url, token, key, &payload).await,
        (StatusCode::OK, body.clone(), true)
    );
    let (status, stale, replay) =
        patch_metadata(&client, &url, token, Uuid::now_v7(), &payload).await;
    assert_eq!(
        (status, stale["code"].as_u64(), replay),
        (StatusCode::CONFLICT, Some(3901), false)
    );
    assert_eq!(stale["details"]["current_revision"], 5);
    let different = json!({"expected_revision":5,"name":"Conflicting"});
    let (status, conflict, replay) = patch_metadata(&client, &url, token, key, &different).await;
    assert_eq!(
        (status, conflict["code"].as_u64(), replay),
        (StatusCode::CONFLICT, Some(3900), false)
    );

    #[derive(QueryableByName)]
    struct DurableWrite {
        #[diesel(sql_type = BigInt)]
        revision: i64,
        #[diesel(sql_type = BigInt)]
        audits: i64,
        #[diesel(sql_type = BigInt)]
        intents: i64,
        #[diesel(sql_type = BigInt)]
        receipts: i64,
    }
    let persisted = diesel::sql_query(
        "SELECT (SELECT revision FROM mp_miniapp.miniapp WHERE tenant_id=$1 AND id=$2 AND name='Updated') AS revision,
                (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND action='dev.apps.update'
                     AND request_id=$3 AND before->>'revision'='4' AND after->>'revision'='5') AS audits,
                (SELECT count(*) FROM mp_search.search_outbox WHERE tenant_id=$1 AND doc_id=$2::uuid::text
                     AND op='upsert') AS intents,
                (SELECT count(*) FROM mp_platform.idempotency_key WHERE tenant_id=$1 AND surface='dev'
                     AND principal='u:81' AND request_id=$3 AND status_code=200 AND response=$4) AS receipts",
    )
    .bind::<SqlUuid,_>(tenant)
    .bind::<SqlUuid,_>(app)
    .bind::<SqlUuid,_>(key)
    .bind::<Jsonb,_>(body)
    .get_result::<DurableWrite>(&mut db)
    .unwrap();
    assert_eq!(
        (
            persisted.revision,
            persisted.audits,
            persisted.intents,
            persisted.receipts
        ),
        (5, 1, 1, 1)
    );

    db.batch_execute(&format!(
        "UPDATE mp_developer.developer_member SET state='removed' WHERE org_id='{org}' AND user_id=81"
    )).unwrap();
    let (status, denied, replay) = patch_metadata(&client, &url, token, key, &payload).await;
    assert_eq!(
        (status, denied["code"].as_u64(), replay),
        (StatusCode::NOT_FOUND, Some(3000), false)
    );
    assert!(denied.get("data").is_none());
    assert!(denied.get("details").is_none());
    db.batch_execute(&format!(
        "UPDATE mp_developer.developer_member SET state='active' WHERE org_id='{org}' AND user_id=81"
    )).unwrap();

    use image::ImageEncoder;
    use mp_server::{
        config::LocalStorageConfig,
        storage::{LocalStorageBackend, StorageBackend},
    };
    let file_id = "metadata-runtime-icon";
    let base_path = directory.path().join("uploads");
    let storage = LocalStorageBackend::new(LocalStorageConfig {
        base_path: base_path.to_str().unwrap().into(),
        ..LocalStorageConfig::default()
    });
    storage.init().await.unwrap();
    let mut icon = Vec::new();
    image::codecs::png::PngEncoder::new(&mut icon)
        .write_image(&vec![0; 144 * 144], 144, 144, image::ExtendedColorType::L8)
        .unwrap();
    let size = icon.len();
    storage
        .upload("private", file_id, icon, Some("image/png"))
        .await
        .unwrap();
    db.batch_execute(&format!(
        "INSERT INTO public.files
          (tenant_id,file_id,original_name,file_size,md5_hash,mime_type,bucket,storage_path,upload_status,uploader_id)
         VALUES ('{tenant}','{file_id}','icon.png',{size},'fixture','image/png','private','private/{file_id}','completed',81);
         ALTER TABLE mp_search.search_outbox ADD CONSTRAINT reject_metadata_projection
           CHECK (doc_id <> '{app}') NOT VALID;"
    )).unwrap();

    let retry_key = Uuid::now_v7();
    let with_icon = json!({"expected_revision":5,"icon_file_id":file_id});
    let (status, failed, replay) =
        patch_metadata(&client, &url, token, retry_key, &with_icon).await;
    assert_eq!(
        (status, failed["code"].as_u64(), replay),
        (StatusCode::SERVICE_UNAVAILABLE, Some(1003), false),
        "{failed}"
    );
    let after_rollback = diesel::sql_query(
        "SELECT (SELECT revision FROM mp_miniapp.miniapp WHERE tenant_id=$1 AND id=$2 AND icon_file_id IS NULL) AS revision,
                (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND action='dev.apps.update') AS audits,
                (SELECT count(*) FROM mp_search.search_outbox WHERE tenant_id=$1 AND doc_id=$2::uuid::text) AS intents,
                (SELECT count(*) FROM mp_platform.idempotency_key WHERE tenant_id=$1 AND request_id=$3) AS receipts",
    )
    .bind::<SqlUuid,_>(tenant)
    .bind::<SqlUuid,_>(app)
    .bind::<SqlUuid,_>(retry_key)
    .get_result::<DurableWrite>(&mut db)
    .unwrap();
    assert_eq!(
        (
            after_rollback.revision,
            after_rollback.audits,
            after_rollback.intents,
            after_rollback.receipts
        ),
        (5, 1, 1, 0)
    );
    db.batch_execute(
        "ALTER TABLE mp_search.search_outbox DROP CONSTRAINT reject_metadata_projection",
    )
    .unwrap();

    let (first, second) = tokio::join!(
        patch_metadata(&client, &url, token, retry_key, &with_icon),
        patch_metadata(&client, &url, token, retry_key, &with_icon),
    );
    assert_eq!((first.0, second.0), (StatusCode::OK, StatusCode::OK));
    assert_eq!(first.1, second.1);
    assert_ne!(
        first.2, second.2,
        "one request must replay the committed response"
    );
    assert_eq!(first.1["data"]["revision"], 6);
    assert_eq!(first.1["data"]["icon_file_id"], file_id);
    let committed = diesel::sql_query(
        "SELECT (SELECT revision FROM mp_miniapp.miniapp a JOIN public.files f ON f.id=a.icon_file_id
                  WHERE a.tenant_id=$1 AND a.id=$2 AND f.file_id=$4) AS revision,
                (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND action='dev.apps.update') AS audits,
                (SELECT count(*) FROM mp_search.search_outbox WHERE tenant_id=$1 AND doc_id=$2::uuid::text) AS intents,
                (SELECT count(*) FROM mp_platform.idempotency_key WHERE tenant_id=$1 AND request_id=$3) AS receipts",
    )
    .bind::<SqlUuid,_>(tenant)
    .bind::<SqlUuid,_>(app)
    .bind::<SqlUuid,_>(retry_key)
    .bind::<Text,_>(file_id)
    .get_result::<DurableWrite>(&mut db)
    .unwrap();
    assert_eq!(
        (
            committed.revision,
            committed.audits,
            committed.intents,
            committed.receipts
        ),
        (6, 2, 2, 1)
    );
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Lists tenant references through the guarded operations surface and resolves them in the same runtime.
#[actix_web::test]
async fn should_select_an_active_tenant_using_the_operations_directory() {
    let (database_url, mut db, tenant) = fixture();
    let suspended = Uuid::now_v7();
    let writer = reqwest::Url::parse(&database_url)
        .unwrap()
        .username()
        .to_owned();
    db.batch_execute(&format!(
        "GRANT mp_ops_readonly TO {writer};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:82','platform_admin','*');
         INSERT INTO public.tenants (id,name,domain,state)
         VALUES ('{suspended}','Suspended','suspended.invalid','suspended');"
    ))
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut process, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let operator = post(
        &client,
        &origin,
        "admin/auth/login",
        None,
        json!({"username":"fixture-ops","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    let operator = enroll_seeded_console(
        &client,
        &origin,
        "admin",
        operator["access_token"].as_str().unwrap(),
    )
    .await;
    let token = operator["access_token"].as_str().unwrap();
    let (status, tenants) = get_console(
        &client,
        &origin,
        "admin/tenants?state=active&page_size=1",
        token,
    )
    .await;
    assert_eq!(
        (status, tenants["code"].as_u64()),
        (StatusCode::OK, Some(0))
    );
    let reference = mp_kernel::ids::PublicIdKind::Tenant.encode(tenant.as_u128());
    assert_eq!(
        tenants["data"][0],
        json!({"tenant_ref":reference,"name":"Console","state":"active"})
    );
    assert_eq!(tenants["pagination"]["total"], 1);

    let check = |reference: String| {
        client
            .get(format!("{origin}/api/v1/admin/tenants"))
            .bearer_auth(token)
            .header("X-Tenant-Id", reference)
            .send()
    };
    let response = check(reference).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let unavailable = mp_kernel::ids::PublicIdKind::Tenant.encode(suspended.as_u128());
    let response = check(unavailable).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(response.json::<Value>().await.unwrap()["code"], 1301);
    let missing = mp_kernel::ids::PublicIdKind::Tenant.encode(Uuid::now_v7().as_u128());
    let response = check(missing).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(response.json::<Value>().await.unwrap()["code"], 1300);
    let response = check("fixture-invalid-tenant".into()).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response.json::<Value>().await.unwrap()["code"], 1001);
    process.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Serves the anonymous website directory and filters, sorts and paginates published announcements.
#[actix_web::test]
async fn should_serve_website_locales_and_active_announcements() {
    let (database_url, mut db, _) = fixture();
    let notices = json!([
        {"id":"older","title_i18n":{"en-US":"Older"},"body_i18n":{"en-US":"Body"},"published_at":"2020-01-01T00:00:00Z"},
        {"id":"expired","title_i18n":{"en-US":"Expired"},"body_i18n":{},"published_at":"2000-01-01T00:00:00Z","expires_at":"2001-01-01T00:00:00Z"},
        {"id":"future","title_i18n":{"en-US":"Future"},"body_i18n":{},"published_at":"2999-01-01T00:00:00Z"},
        {"id":"newer","title_i18n":{"zh-CN":"上线"},"body_i18n":{"zh-CN":"正文"},"published_at":"2020-01-02T00:00:00Z","internal":"omit"}
    ]);
    diesel::sql_query(
        "INSERT INTO mp_platform.platform_settings (key,value)
         VALUES ('announcements',$1), ('locales','[\"ja-JP\",\"zh-CN\"]')
         ON CONFLICT (key) DO UPDATE SET value=excluded.value",
    )
    .bind::<Jsonb, _>(notices)
    .execute(&mut db)
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let read = |path: &'static str| client.get(format!("{origin}/api/v1/public/{path}")).send();
    let response = read("locales").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        response.json::<Value>().await.unwrap()["data"],
        json!({
            "supported":["ja-JP", "zh-CN"], "default":"zh-CN"
        })
    );

    let response = read("announcements?page=1&page_size=1").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let first: Value = response.json().await.unwrap();
    assert_eq!(first["data"][0]["id"], "newer");
    assert_eq!(first["data"][0]["title_i18n"], json!({"zh-CN":"上线"}));
    assert!(first["data"][0].get("internal").is_none());
    assert_eq!(first["pagination"]["total"], 2);
    assert_eq!(first["pagination"]["total_pages"], 2);

    diesel::sql_query(
        "UPDATE mp_platform.platform_settings SET value='[]' WHERE key='announcements'",
    )
    .execute(&mut db)
    .unwrap();
    let response = read("announcements?page=2&page_size=1").await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let second: Value = response.json().await.unwrap();
    assert_eq!(second["data"][0]["id"], "older");
    let response = read("announcements?page_size=0").await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Reads test token claims to locate the Redis proof returned by the shipping API.
fn console_token_claims(token: &Value) -> Value {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let encoded = token.as_str().unwrap().split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded).unwrap()).unwrap()
}

/// Publishes proof on each actual TOTP path without treating recovery or refresh as TOTP.
#[actix_web::test]
async fn should_publish_step_up_proof_only_for_committed_totp() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_kernel::kms::{KmsEnvelope, LocalKmsEnvelope};

    let (database_url, mut owner, tenant) = fixture();
    let directory = tempfile::tempdir().unwrap();
    let redis = std::env::var("MP_TEST_REDIS_URL").unwrap();
    let prefix = format!("console-step-up-origins-{}", Uuid::new_v4().simple());
    let (mut server, captcha, client, origin) =
        running_console_with_cache(&database_url, directory.path(), &redis, &prefix).await;
    let cache = CacheClient::open(
        &redis,
        CacheKeyspace::new("development", Some(&prefix)).unwrap(),
    )
    .unwrap();
    let mut cache = cache.connect().await.unwrap();
    let proof_key = |token: &Value| {
        let claims = console_token_claims(token);
        format!("mp:stepup:{}", claims["sid"].as_str().unwrap())
    };

    let fixture_secret = b"12345678901234567890";
    let kms =
        LocalKmsEnvelope::from_file("development", &directory.path().join("kms.key")).unwrap();
    let envelope = kms
        .wrap("console-runtime-fixture", fixture_secret)
        .await
        .unwrap();
    diesel::sql_query(
        "UPDATE public.users SET mfa_enabled=true,mfa_secret_enc=$1 WHERE id IN (81,83)",
    )
    .bind::<diesel::sql_types::Binary, _>(envelope)
    .execute(&mut owner)
    .unwrap();
    let uri = format!(
        "otpauth://totp/fixture?secret={}",
        data_encoding::BASE32_NOPAD.encode(fixture_secret)
    );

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
    assert_eq!(
        cache
            .get::<Option<Vec<u8>>>(&proof_key(&ops["access_token"]))
            .await
            .unwrap(),
        None
    );
    let enrolled = post(
        &client,
        &origin,
        "admin/auth/mfa:enroll",
        ops["access_token"].as_str(),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    let upgraded = post(&client, &origin, "admin/auth/mfa:verify", ops["access_token"].as_str(),
        json!({"challenge_id":enrolled["challenge_id"],"totp":enrollment_totp(enrolled["otpauth_uri"].as_str().unwrap(),0)}),
        StatusCode::OK, 0).await;
    assert_eq!(
        proof_key(&upgraded["access_token"]),
        proof_key(&ops["access_token"])
    );
    let (status, profile) = get_console(
        &client,
        &origin,
        "admin/user/info",
        ops["access_token"].as_str().unwrap(),
    )
    .await;
    assert_eq!(
        (status, profile["code"].as_u64()),
        (StatusCode::UNAUTHORIZED, Some(1102))
    );

    let dev = post(&client, &origin, "dev/auth/login", None,
        json!({"username":"dev@fixture.invalid","password":PASSWORD,"totp":enrollment_totp(&uri,0)}),
        StatusCode::OK, 0).await;
    let pending = post(
        &client,
        &origin,
        "tenant/auth/login",
        None,
        json!({"username":"fixture-staff","password":PASSWORD}),
        StatusCode::UNAUTHORIZED,
        1104,
    )
    .await;
    let staff = post(
        &client,
        &origin,
        "tenant/auth/mfa:verify",
        None,
        json!({"challenge_id":pending["challenge_id"],"totp":enrollment_totp(&uri,0)}),
        StatusCode::OK,
        0,
    )
    .await;

    for (surface, id, actor_tenant, token) in [
        ("mp-ops", 82, Uuid::nil(), &upgraded["access_token"]),
        ("mp-dev", 81, tenant, &dev["access_token"]),
        ("mp-tenant", 83, tenant, &staff["access_token"]),
    ] {
        let raw = cache
            .get::<Option<Vec<u8>>>(&proof_key(token))
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("a committed TOTP must publish the {surface} proof"));
        let proof: Value = serde_json::from_slice(&raw).unwrap();
        let claims = console_token_claims(token);
        assert_eq!(proof["audience"], surface);
        assert_eq!(proof["tenant_id"], json!(actor_tenant));
        assert_eq!(proof["user_id"], id);
        assert_eq!(proof["session_id"], claims["sid"]);
        assert_eq!(claims["mfa"], true);
        let age = chrono::Utc::now().timestamp() - proof["verified_at"].as_i64().unwrap();
        assert!((0..300).contains(&age));
    }

    let pending = post(
        &client,
        &origin,
        "admin/auth/login",
        None,
        json!({"username":"fixture-ops","password":PASSWORD}),
        StatusCode::UNAUTHORIZED,
        1104,
    )
    .await;
    let recovered = post(&client, &origin, "admin/auth/mfa:verify", None,
        json!({"challenge_id":pending["challenge_id"], "recovery_code":enrolled["recovery_codes"][0]}),
        StatusCode::OK, 0).await;
    let recovered_key = proof_key(&recovered["access_token"]);
    assert_ne!(recovered_key, proof_key(&upgraded["access_token"]));
    assert_eq!(
        cache.get::<Option<Vec<u8>>>(&recovered_key).await.unwrap(),
        None
    );

    let refreshed = post(
        &client,
        &origin,
        "admin/auth/refresh",
        None,
        json!({"refresh_token":recovered["refresh_token"]}),
        StatusCode::OK,
        0,
    )
    .await;
    assert_eq!(proof_key(&refreshed["access_token"]), recovered_key);
    assert_eq!(
        cache.get::<Option<Vec<u8>>>(&recovered_key).await.unwrap(),
        None
    );

    let token = staff["access_token"].as_str().unwrap();
    post(
        &client,
        &origin,
        "tenant/auth/logout",
        Some(token),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    let (status, profile) = get_console(&client, &origin, "tenant/user/info", token).await;
    assert_eq!(
        (status, profile["code"].as_u64()),
        (StatusCode::UNAUTHORIZED, Some(1102))
    );
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Checks the real approval route using three permitted operations roles, a reviewer and a developer.
#[actix_web::test]
async fn should_list_scoped_approvals_with_only_public_fields() {
    use diesel::r2d2::{ConnectionManager, Pool};
    use mp_kernel::{
        ids::PublicIdKind,
        kms::{KmsEnvelope, LocalKmsEnvelope},
    };
    use mp_server::{
        ttl_cleaner::ApprovalExpiryCleaner,
        worker::{lease, SystemClock, Worker, WorkerCtx},
    };
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;
    let (database_url, mut owner, tenant) = fixture();
    let other = Uuid::now_v7();
    let writer = reqwest::Url::parse(&database_url)
        .unwrap()
        .username()
        .to_owned();
    let recent = "00000000-0000-7000-8000-000000000003";
    let earlier = "00000000-0000-7000-8000-000000000002";
    let foreign = "00000000-0000-7000-8000-000000000001";
    owner.batch_execute(&format!(
        "GRANT mp_ops_readonly TO {writer};
         GRANT mp_platform_app TO {writer};
         GRANT mp_audit_worker TO {writer} WITH INHERIT FALSE, SET TRUE;
         INSERT INTO public.tenants (id,name,domain) VALUES ('{other}','Outside','approval-other.invalid');
         INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind)
         SELECT fixture.id, u.tenant_id, fixture.name, fixture.name || '@fixture.invalid', u.password_hash, u.account_kind
         FROM public.users u CROSS JOIN (VALUES
             (84,'approval-security'), (85,'approval-auditor'), (86,'approval-reviewer')
         ) AS fixture(id,name) WHERE u.id=82;
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES
           ('g','u:82','platform_admin','*'),('g','u:84','platform_security','*'),
           ('g','u:85','platform_auditor','*'),('g','u:86','platform_reviewer','*');
         INSERT INTO mp_audit.approval
            (id,tenant_id,action,resource_ref,payload,requested_by,state,created_at,expires_at)
         VALUES
            ('{recent}','{tenant}','tenant.suspend','fixture-target',
             jsonb_build_object('reason','sample reason','secret','private sentinel'),82,'pending',now(),now()+interval '1 day'),
            ('{earlier}','{tenant}','tenant.unsuspend','fixture-target',
             jsonb_build_object('reason',jsonb_build_object('details','nested sentinel')),
             84,'executed',now(),now()+interval '1 day'),
            ('{foreign}','{other}','tenant.suspend','other-target',
             jsonb_build_object('reason','other reason'),82,'pending',now(),now()+interval '1 day');"
    )).unwrap();

    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let secret = b"12345678901234567890";
    let kms =
        LocalKmsEnvelope::from_file("development", &directory.path().join("kms.key")).unwrap();
    let envelope = kms.wrap("console-runtime-fixture", secret).await.unwrap();
    diesel::sql_query(
        "UPDATE public.users SET mfa_enabled=true,mfa_secret_enc=$1 WHERE id IN (82,84,85,86)",
    )
    .bind::<diesel::sql_types::Binary, _>(envelope)
    .execute(&mut owner)
    .unwrap();
    let uri = format!(
        "otpauth://totp/fixture?secret={}",
        data_encoding::BASE32_NOPAD.encode(secret)
    );
    let read = |token: &str, page: u32, tenant_ref: Option<&str>| {
        let mut request = client
            .get(format!(
                "{origin}/api/v1/admin/approvals?page={page}&page_size=1"
            ))
            .bearer_auth(token);
        if let Some(tenant_ref) = tenant_ref {
            request = request.header("X-Tenant-Id", tenant_ref);
        }
        request.send()
    };
    let scope = PublicIdKind::Tenant.encode(tenant.as_u128());
    let mut audit_reader = String::new();
    for operator in [
        "fixture-ops",
        "approval-security",
        "approval-auditor",
        "approval-reviewer",
    ] {
        let login = post(
            &client,
            &origin,
            "admin/auth/login",
            None,
            json!({"username":operator,"password":PASSWORD,"totp":enrollment_totp(&uri,0)}),
            StatusCode::OK,
            0,
        )
        .await;
        let token = login["access_token"].as_str().unwrap();
        if operator == "approval-auditor" {
            audit_reader = token.to_owned();
        }
        let response = read(token, 1, Some(&scope)).await.unwrap();
        let status = response.status();
        let body: Value = response.json().await.unwrap();
        if operator == "approval-reviewer" {
            assert_eq!(
                (status, body["code"].as_u64()),
                (StatusCode::FORBIDDEN, Some(1103)),
                "{body}"
            );
            assert!(body.get("data").is_none());
            continue;
        }
        assert_eq!(
            (status, body["code"].as_u64()),
            (StatusCode::OK, Some(0)),
            "{body}"
        );
        assert_eq!(body["pagination"]["total"], 2);
        let approval = &body["data"][0];
        assert_eq!(approval["approval_id"], recent);
        assert_eq!(approval["action"], "tenant.suspend");
        assert_eq!(approval["resource_ref"], "fixture-target");
        assert_eq!(approval["reason"], "sample reason");
        assert_eq!(approval["state"], "pending");
        assert!(approval.get("requested_by").is_some());
        assert!(approval["created_at"].is_string() && approval["expires_at"].is_string());
        assert!(
            approval.get("payload").is_none() && !body.to_string().contains("private sentinel")
        );
        let second = read(token, 2, Some(&scope)).await.unwrap();
        assert_eq!(second.status(), StatusCode::OK);
        let second: Value = second.json().await.unwrap();
        assert_eq!(second["data"][0]["approval_id"], earlier);
        assert_eq!(second["data"][0]["state"], "executed");
        assert!(second["data"][0]["reason"].is_null());
        assert!(!second.to_string().contains("nested sentinel"));
        let unscoped = read(token, 3, None).await.unwrap();
        assert_eq!(unscoped.status(), StatusCode::OK);
        let unscoped: Value = unscoped.json().await.unwrap();
        assert_eq!(unscoped["pagination"]["total"], 3);
        assert_eq!(unscoped["data"][0]["approval_id"], foreign);
    }

    owner
        .batch_execute(&format!(
            "UPDATE mp_audit.approval SET expires_at=now()-interval '1 second' WHERE id='{recent}'"
        ))
        .unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(database_url.as_str()))
        .unwrap();
    let cleaner = ApprovalExpiryCleaner::new(Arc::new(SystemClock));
    let holder = "approval-directory-expiry-fixture";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        cleaner.name(),
        holder,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        cleaner
            .tick(&WorkerCtx {
                pool,
                name: cleaner.name(),
                domain: cleaner.domain(),
                holder: holder.to_owned(),
                fencing,
                cancel: CancellationToken::new(),
            })
            .await
            .unwrap(),
        1
    );
    let expired = read(&audit_reader, 1, Some(&scope)).await.unwrap();
    assert_eq!(expired.status(), StatusCode::OK);
    let expired: Value = expired.json().await.unwrap();
    assert_eq!(expired["data"][0]["approval_id"], recent);
    assert_eq!(expired["data"][0]["state"], "expired");

    let developer = post(
        &client,
        &origin,
        "dev/auth/login",
        None,
        json!({"username":"dev@fixture.invalid","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    let cross = read(developer["access_token"].as_str().unwrap(), 1, None)
        .await
        .unwrap();
    assert_eq!(cross.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(cross.json::<Value>().await.unwrap()["code"], 1102);
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Confirms that a real operator opens each approval once while the tenants retain their state.
#[actix_web::test]
async fn should_submit_tenant_approval_without_changing_tenant_state() {
    use mp_kernel::{
        ids::PublicIdKind,
        kms::{KmsEnvelope, LocalKmsEnvelope},
    };

    let (database_url, mut owner, tenant) = fixture();
    let suspended = Uuid::now_v7();
    let writer = reqwest::Url::parse(&database_url)
        .unwrap()
        .username()
        .to_owned();
    owner
        .batch_execute(&format!(
            "GRANT mp_audit_app, mp_saas_app, mp_ops_readonly TO {writer};
         INSERT INTO public.tenants (id,name,domain,state,revision)
           VALUES ('{suspended}','Suspended','approval-suspended.invalid','suspended',12);
         UPDATE public.tenants SET revision=7 WHERE id='{tenant}';
         INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind)
           SELECT 84,tenant_id,'second-operator','second@fixture.invalid',password_hash,account_kind
           FROM public.users WHERE id=82;
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES
           ('g','u:82','platform_security','*'),('g','u:84','platform_admin','*');"
        ))
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let secret = b"12345678901234567890";
    let kms =
        LocalKmsEnvelope::from_file("development", &directory.path().join("kms.key")).unwrap();
    let envelope = kms.wrap("console-runtime-fixture", secret).await.unwrap();
    diesel::sql_query("UPDATE public.users SET mfa_enabled=true,mfa_secret_enc=$1 WHERE id=82")
        .bind::<diesel::sql_types::Binary, _>(envelope)
        .execute(&mut owner)
        .unwrap();
    let uri = format!(
        "otpauth://totp/fixture?secret={}",
        data_encoding::BASE32_NOPAD.encode(secret)
    );
    let login = post(
        &client,
        &origin,
        "admin/auth/login",
        None,
        json!({"username":"fixture-ops","password":PASSWORD,"totp":enrollment_totp(&uri,0)}),
        StatusCode::OK,
        0,
    )
    .await;
    let token = login["access_token"].as_str().unwrap();
    let target = PublicIdKind::Tenant.encode(tenant.as_u128());
    let other = PublicIdKind::Tenant.encode(suspended.as_u128());
    let send = |target: &str,
                action: &str,
                selection: Option<&str>,
                id: Uuid,
                revision: i64,
                reason: &str| {
        let mut request = client
            .post(format!("{origin}/api/v1/admin/tenants/{target}:{action}"))
            .bearer_auth(token)
            .header("X-Request-Id", id.to_string())
            .json(&json!({"expected_revision":revision,"reason":reason}));
        if let Some(selection) = selection {
            request = request.header("X-Tenant-Id", selection);
        }
        request.send()
    };
    let id = Uuid::now_v7();
    let (first, second) = tokio::join!(
        send(
            &target,
            "suspend",
            Some(&target),
            id,
            7,
            "Security investigation"
        ),
        send(&target, "suspend", None, id, 7, "Security investigation"),
    );
    let first = first.unwrap();
    let second = second.unwrap();
    let first_status = first.status();
    let second_status = second.status();
    let replay_count = usize::from(first.headers().contains_key("x-idempotent-replay"))
        + usize::from(second.headers().contains_key("x-idempotent-replay"));
    let first: Value = first.json().await.unwrap();
    let second: Value = second.json().await.unwrap();
    assert_eq!(
        (first_status, first["code"].as_i64()),
        (StatusCode::ACCEPTED, Some(3902)),
        "{first}"
    );
    assert_eq!(second_status, StatusCode::ACCEPTED, "{second}");
    assert_eq!(first, second);
    assert_eq!(replay_count, 1);
    let approval = Uuid::parse_str(first["details"]["approval_id"].as_str().unwrap()).unwrap();

    let mismatch = send(
        &other,
        "unsuspend",
        Some(&target),
        id,
        12,
        "Review completed",
    )
    .await
    .unwrap();
    assert_eq!(mismatch.status(), StatusCode::FORBIDDEN);
    let mismatch: Value = mismatch.json().await.unwrap();
    assert_eq!(mismatch["code"], 1103);
    let changed = send(&target, "suspend", None, id, 7, "Changed reason")
        .await
        .unwrap();
    assert_eq!(changed.status(), StatusCode::CONFLICT);
    assert_eq!(changed.json::<Value>().await.unwrap()["code"], 3900);
    let stale = send(
        &target,
        "suspend",
        None,
        Uuid::now_v7(),
        6,
        "Security investigation",
    )
    .await
    .unwrap();
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let stale: Value = stale.json().await.unwrap();
    assert_eq!(stale["code"], 3901);
    assert_eq!(stale["details"]["current_revision"], 7);

    let restore = send(
        &other,
        "unsuspend",
        Some(&other),
        id,
        12,
        "Review completed",
    )
    .await
    .unwrap();
    assert_eq!(restore.status(), StatusCode::ACCEPTED);
    let restore: Value = restore.json().await.unwrap();
    assert_eq!(restore["code"], 3902);
    let restored = Uuid::parse_str(restore["details"]["approval_id"].as_str().unwrap()).unwrap();
    assert_ne!(approval, restored);

    #[derive(QueryableByName)]
    struct Evidence {
        #[diesel(sql_type = Jsonb)]
        proof: Value,
    }
    let read = |owner: &mut PgConnection, target: Uuid, approval: Uuid| {
        diesel::sql_query(
            "SELECT jsonb_build_object(
               'tenant_state', t.state, 'tenant_revision', t.revision,
               'approval_state', a.state, 'approval_action', a.action,
               'approval_payload', a.payload, 'requested_by', a.requested_by,
               'validity', extract(epoch FROM a.expires_at - a.created_at)::bigint,
               'approvals', (SELECT count(*) FROM mp_audit.approval WHERE tenant_id=$1),
               'notifications', (SELECT count(*) FROM mp_notify.inbox_item
                 WHERE kind='approval.requested' AND surface='admin' AND recipient_user_id=84
                   AND tenant_id='00000000-0000-0000-0000-000000000000'
                   AND params->>'approval_id'=$2::uuid::text),
               'mail', (SELECT count(*) FROM mp_notify.mail_queue
                 WHERE template='approval.requested' AND to_addr='second@fixture.invalid'
                   AND params->>'approval_id'=$2::uuid::text),
               'audit', (SELECT count(*) FROM mp_audit.audit_log
                 WHERE tenant_id=$1 AND action='approval.requested' AND request_id=$3),
               'revocations', (SELECT count(*) FROM mp_auth.revocation_job WHERE tenant_id=$1)
             ) AS proof
             FROM public.tenants t JOIN mp_audit.approval a ON a.tenant_id=t.id WHERE t.id=$1 AND a.id=$2",
        )
        .bind::<SqlUuid, _>(target)
        .bind::<SqlUuid, _>(approval)
        .bind::<SqlUuid, _>(id)
        .get_result::<Evidence>(owner).unwrap().proof
    };
    for (target, approval, state, revision, action) in [
        (tenant, approval, "active", 7, "tenant.suspend"),
        (suspended, restored, "suspended", 12, "tenant.unsuspend"),
    ] {
        let proof = read(&mut owner, target, approval);
        assert_eq!(proof["tenant_state"], state, "{proof}");
        assert_eq!(proof["tenant_revision"], revision);
        assert_eq!(proof["approval_state"], "pending");
        assert_eq!(proof["approval_action"], action);
        assert_eq!(proof["approval_payload"]["expected_revision"], revision);
        assert_eq!(
            proof["approval_payload"]["requester_role"],
            "platform_security"
        );
        assert_eq!(proof["requested_by"], 82);
        assert_eq!(proof["validity"], 86400);
        for key in ["approvals", "notifications", "mail", "audit"] {
            assert_eq!(proof[key], 1, "{proof}");
        }
        assert_eq!(proof["revocations"], 0);
    }

    owner
        .batch_execute(
            "CREATE FUNCTION public.fail_approval_mail() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RAISE EXCEPTION 'fixture blocked email'; END $$;
         CREATE TRIGGER fail_approval_mail BEFORE INSERT ON mp_notify.mail_queue
         FOR EACH ROW WHEN (NEW.template='approval.requested')
         EXECUTE FUNCTION public.fail_approval_mail();",
        )
        .unwrap();
    let failed_id = Uuid::now_v7();
    let failed = send(
        &target,
        "suspend",
        None,
        failed_id,
        7,
        "Rolled back with the outbox",
    )
    .await
    .unwrap();
    assert_eq!(failed.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed.json::<Value>().await.unwrap()["code"], 1003);
    let rolled_back = diesel::sql_query(
        "SELECT jsonb_build_object(
            'approvals', (SELECT count(*) FROM mp_audit.approval),
            'audit', (SELECT count(*) FROM mp_audit.audit_log WHERE action='approval.requested'),
            'inbox', (SELECT count(*) FROM mp_notify.inbox_item WHERE kind='approval.requested'),
            'mail', (SELECT count(*) FROM mp_notify.mail_queue WHERE template='approval.requested'),
            'receipt', (SELECT count(*) FROM mp_platform.idempotency_key WHERE request_id=$1)
         ) AS proof",
    )
    .bind::<SqlUuid, _>(failed_id)
    .get_result::<Evidence>(&mut owner)
    .unwrap()
    .proof;
    assert_eq!(
        rolled_back,
        json!({"approvals":2,"audit":2,"inbox":2,"mail":2,"receipt":0})
    );

    owner.batch_execute(
        "DELETE FROM public.casbin_rule WHERE ptype='g' AND v0='u:82' AND v1='platform_security' AND v2='*';"
    ).unwrap();
    let revoked = send(&target, "suspend", None, id, 7, "Security investigation")
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::FORBIDDEN);
    assert_eq!(revoked.json::<Value>().await.unwrap()["code"], 1103);
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Exercises two-person decisions and the atomic tenant transition over the real operations API.
#[actix_web::test]
async fn should_apply_only_one_authorized_tenant_approval() {
    use mp_kernel::{
        ids::PublicIdKind,
        kms::{KmsEnvelope, LocalKmsEnvelope},
    };

    let (database_url, mut owner, tenant) = fixture();
    let writer = reqwest::Url::parse(&database_url)
        .unwrap()
        .username()
        .to_owned();
    let other = Uuid::now_v7();
    let expired = Uuid::now_v7();
    let stale = Uuid::now_v7();
    let forbidden = Uuid::now_v7();
    let race = Uuid::now_v7();
    let target = PublicIdKind::Tenant.encode(tenant.as_u128());
    let race_target = PublicIdKind::Tenant.encode(other.as_u128());
    owner.batch_execute(&format!(
        "GRANT mp_audit_app, mp_saas_app, mp_auth_app, mp_dist_app, mp_ops_readonly TO {writer};
         INSERT INTO public.tenants (id,name,domain,state,revision)
           VALUES ('{other}','Race','approval-decision-race.invalid','active',9);
         UPDATE public.tenants SET revision=7 WHERE id='{tenant}';
         INSERT INTO public.users (id,tenant_id,username,email,password_hash,account_kind)
           SELECT new.id,u.tenant_id,new.name,new.name||'@fixture.invalid',u.password_hash,u.account_kind
             FROM public.users u CROSS JOIN (VALUES (84,'approval-admin'),(85,'approval-security')) new(id,name)
            WHERE u.id=82;
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES
           ('g','u:82','platform_security','*'),('g','u:84','platform_admin','*'),('g','u:85','platform_security','*'),
           ('g','u:83','tenant_owner','{tenant}');
         INSERT INTO mp_audit.approval (id,tenant_id,action,resource_ref,payload,requested_by,expires_at)
           VALUES ('{expired}','{tenant}','tenant.suspend','{target}',
                   jsonb_build_object('expected_revision',7,'requester_role','platform_security','reason','expired'),82,now()-interval '1 second'),
                  ('{stale}','{tenant}','tenant.suspend','{target}',
                   jsonb_build_object('expected_revision',6,'requester_role','platform_security','reason','stale'),82,now()+interval '1 hour'),
                  ('{forbidden}','{tenant}','tenant.suspend','{target}',
                   jsonb_build_object('expected_revision',7,'requester_role','platform_admin','reason','admin request'),84,now()+interval '1 hour'),
                  ('{race}','{other}','tenant.suspend','{race_target}',
                   jsonb_build_object('expected_revision',9,'requester_role','platform_security','reason','race'),82,now()+interval '1 hour');"
    )).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let kms_key = directory.path().join("kms.key");
    fs::write(&kms_key, [91; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    #[cfg(feature = "miniapp-distribution")]
    let manifest = {
        fs::write(
            directory.path().join("cdn.envelope"),
            kms.wrap("console-fixture-cdn", &[61; 32]).await.unwrap(),
        )
        .unwrap();
        seed_approval_distribution(&mut owner, &database_url, tenant)
    };
    let (mut server, captcha, client, origin) =
        running_console(&database_url, directory.path()).await;
    let secret = b"12345678901234567890";
    let envelope = kms.wrap("console-runtime-fixture", secret).await.unwrap();
    diesel::sql_query(
        "UPDATE public.users SET mfa_enabled=true,mfa_secret_enc=$1 WHERE id IN (82,84,85)",
    )
    .bind::<diesel::sql_types::Binary, _>(envelope)
    .execute(&mut owner)
    .unwrap();
    let uri = format!(
        "otpauth://totp/fixture?secret={}",
        data_encoding::BASE32_NOPAD.encode(secret)
    );
    let mut ops = Vec::new();
    for username in ["fixture-ops", "approval-admin", "approval-security"] {
        let login = post(
            &client,
            &origin,
            "admin/auth/login",
            None,
            json!({"username":username,"password":PASSWORD,"totp":enrollment_totp(&uri,0)}),
            StatusCode::OK,
            0,
        )
        .await;
        ops.push(login["access_token"].as_str().unwrap().to_owned());
    }
    let (requester, admin, security) = (&ops[0], &ops[1], &ops[2]);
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
    let decide = |id: Uuid, action: &str, actor: &str, key: Uuid, scope: Option<&str>| {
        let mut req = client
            .post(format!("{origin}/api/v1/admin/approvals/{id}:{action}"))
            .bearer_auth(actor)
            .header("X-Request-Id", key.to_string())
            .json(&json!({}));
        if let Some(scope) = scope {
            req = req.header("X-Tenant-Id", scope);
        }
        req.send()
    };
    let submit = |action: &str, revision: i64| {
        client
            .post(format!("{origin}/api/v1/admin/tenants/{target}:{action}"))
            .bearer_auth(requester)
            .header("X-Tenant-Id", &target)
            .header("X-Request-Id", Uuid::now_v7().to_string())
            .json(&json!({"expected_revision":revision,"reason":"Security review"}))
            .send()
    };
    let response = submit("suspend", 7).await.unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let data: Value = response.json().await.unwrap();
    let approval: Uuid = data["details"]["approval_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    for (id, actor, action, scope, status, code) in [
        (
            approval,
            requester,
            "approve",
            None,
            StatusCode::FORBIDDEN,
            1103,
        ),
        (
            approval,
            requester,
            "reject",
            None,
            StatusCode::FORBIDDEN,
            1103,
        ),
        (
            forbidden,
            security,
            "approve",
            None,
            StatusCode::FORBIDDEN,
            1103,
        ),
        (
            forbidden,
            security,
            "reject",
            None,
            StatusCode::FORBIDDEN,
            1103,
        ),
        (
            approval,
            admin,
            "approve",
            Some(race_target.as_str()),
            StatusCode::FORBIDDEN,
            1103,
        ),
        (expired, admin, "approve", None, StatusCode::CONFLICT, 3900),
        (expired, admin, "reject", None, StatusCode::CONFLICT, 3900),
        (stale, admin, "approve", None, StatusCode::CONFLICT, 3901),
    ] {
        let res = decide(id, action, actor, Uuid::now_v7(), scope)
            .await
            .unwrap();
        let actual_status = res.status();
        let body: Value = res.json().await.unwrap();
        assert_eq!(
            (actual_status, body["code"].as_i64()),
            (status, Some(code)),
            "{action} {id}: {body}"
        );
    }

    #[derive(QueryableByName)]
    struct Evidence {
        #[diesel(sql_type = Jsonb)]
        proof: Value,
    }
    let inspect = |owner: &mut PgConnection, tenant: Uuid, approval: Uuid| {
        diesel::sql_query(
            "SELECT jsonb_build_object('state',t.state,'revision',t.revision,'approval',a.state,
                 'actor',a.approved_by,'jobs',(SELECT count(*) FROM mp_auth.revocation_job
                   WHERE tenant_id=t.id AND reason='tenant_suspended'),
                 'audit',(SELECT count(*) FROM mp_audit.audit_log
                   WHERE tenant_id=t.id AND action IN ('approval.rejected','approval.executed')
                     AND after->>'approval_id'=a.id::text)
                 ) AS proof
               FROM public.tenants t JOIN mp_audit.approval a ON a.tenant_id=t.id WHERE t.id=$1 AND a.id=$2",
        )
        .bind::<SqlUuid,_>(tenant).bind::<SqlUuid,_>(approval)
        .get_result::<Evidence>(owner).unwrap().proof
    };
    let before = inspect(&mut owner, tenant, approval);
    assert_eq!(
        before,
        json!({"state":"active","revision":7,"approval":"pending","actor":null,"jobs":0,"audit":0})
    );
    #[cfg(feature = "miniapp-distribution")]
    assert_approval_manifest(&client, &origin, &manifest, StatusCode::OK, 0).await;
    let key = Uuid::now_v7();
    owner.batch_execute(
        "CREATE FUNCTION public.fail_tenant_revocation() RETURNS trigger LANGUAGE plpgsql
         AS $$ BEGIN RAISE EXCEPTION 'fixture blocked revocation'; END $$;
         CREATE TRIGGER fail_tenant_revocation BEFORE INSERT ON mp_auth.revocation_job
           FOR EACH ROW WHEN (NEW.reason='tenant_suspended') EXECUTE FUNCTION public.fail_tenant_revocation();"
    ).unwrap();
    let failed = decide(approval, "approve", admin, key, Some(&target))
        .await
        .unwrap();
    assert_eq!(failed.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed.json::<Value>().await.unwrap()["code"], 1003);
    assert_eq!(inspect(&mut owner, tenant, approval), before);
    owner
        .batch_execute("DROP TRIGGER fail_tenant_revocation ON mp_auth.revocation_job")
        .unwrap();

    let applied = decide(approval, "approve", admin, key, Some(&target))
        .await
        .unwrap();
    assert_eq!(applied.status(), StatusCode::OK);
    let applied: Value = applied.json().await.unwrap();
    assert_eq!(applied["data"]["state"], "executed");
    let replayed = decide(approval, "approve", admin, key, Some(&target))
        .await
        .unwrap();
    assert_eq!(replayed.status(), StatusCode::OK);
    assert_eq!(replayed.headers()["x-idempotent-replay"], "true");
    assert_eq!(replayed.json::<Value>().await.unwrap(), applied);
    assert_eq!(
        inspect(&mut owner, tenant, approval),
        json!({"state":"suspended","revision":8,"approval":"executed","actor":84,"jobs":1,"audit":1})
    );
    #[cfg(feature = "miniapp-distribution")]
    {
        assert_approval_manifest(&client, &origin, &manifest, StatusCode::NOT_FOUND, 3301).await;
        consume_approval_revocation(&mut owner, &database_url).await;
    }

    let restore = submit("unsuspend", 8).await.unwrap();
    assert_eq!(restore.status(), StatusCode::ACCEPTED);
    let restored: Value = restore.json().await.unwrap();
    let restored_id: Uuid = restored["details"]["approval_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let restored = decide(restored_id, "approve", admin, Uuid::now_v7(), Some(&target))
        .await
        .unwrap();
    assert_eq!(restored.status(), StatusCode::OK);
    post(
        &client,
        &origin,
        "tenant/auth/refresh",
        None,
        json!({"refresh_token":staff["refresh_token"]}),
        StatusCode::UNAUTHORIZED,
        1102,
    )
    .await;
    assert_eq!(
        inspect(&mut owner, tenant, restored_id),
        json!({"state":"active","revision":9,"approval":"executed","actor":84,"jobs":1,"audit":1})
    );
    #[cfg(feature = "miniapp-distribution")]
    {
        assert_approval_manifest(&client, &origin, &manifest, StatusCode::OK, 0).await;
        assert_approval_effects(&mut owner, tenant, manifest.expires_at);
    }

    let (accept, reject) = tokio::join!(
        decide(race, "approve", admin, Uuid::now_v7(), Some(&race_target)),
        decide(race, "reject", security, Uuid::now_v7(), Some(&race_target)),
    );
    let accept = accept.unwrap().status();
    let reject = reject.unwrap().status();
    let race_proof = inspect(&mut owner, other, race);
    if accept == StatusCode::OK {
        assert_eq!(reject, StatusCode::CONFLICT);
        assert_eq!(
            race_proof,
            json!({"state":"suspended","revision":10,"approval":"executed","actor":84,"jobs":1,"audit":1})
        );
    } else {
        assert_eq!((accept, reject), (StatusCode::CONFLICT, StatusCode::OK));
        assert_eq!(
            race_proof,
            json!({"state":"active","revision":9,"approval":"rejected","actor":null,"jobs":0,"audit":1})
        );
    }
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Creates an eligible release and the credentials used across the suspend/restore cycle.
#[cfg(feature = "miniapp-distribution")]
fn seed_approval_distribution(
    owner: &mut PgConnection,
    database_url: &str,
    tenant: Uuid,
) -> mp_server::repository::diesel_impl::manifest_token::IssuedManifestToken {
    use mp_server::repository::diesel_impl::manifest_token::ManifestTokenRepository;

    let host = Uuid::now_v7();
    let id = Uuid::now_v7();
    let app = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
         VALUES ('{host}','{tenant}','approval-host','Approval Host',ARRAY['ios']);
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,platform)
         VALUES ('{id}','{tenant}','{host}',decode(repeat('ab',32),'hex'),decode(repeat('cd',32),'hex'),'ios');"
    )).unwrap();
    let device = manifest_fixture::Device { tenant, host, id };
    manifest_fixture::seed_manifest_release(owner, &device, app, "stable", 7200, "1.8.0");
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.oauth_client(tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events)
         VALUES ('{tenant}','{app}','production','approval-client','https://webhook.fixture.invalid',ARRAY['app.listing_changed']),
                ('{tenant}','{app}','sandbox','unsubscribed-client','https://webhook.fixture.invalid',ARRAY['version.published']);
         INSERT INTO mp_auth.refresh_family(tenant_id,client_id,device_key_id,absolute_expires_at)
         VALUES ('{tenant}','approval-client','{id}',now()+interval '1 day');
         INSERT INTO mp_auth.access_token(token_hash,tenant_id,kind,client_id,scopes,refresh_family_id,expires_at)
         SELECT decode(repeat('ab',32),'hex'),tenant_id,'user',client_id,ARRAY['profile'],id,now()+interval '15 minutes'
           FROM mp_auth.refresh_family WHERE tenant_id='{tenant}';
         INSERT INTO mp_auth.device_session(token_hash,tenant_id,device_key_id,expires_at)
         VALUES (decode(repeat('bc',32),'hex'),'{tenant}','{id}',now()+interval '1 day');"
    )).unwrap();
    let mut restricted = PgConnection::establish(database_url).unwrap();
    ManifestTokenRepository::issue(
        &mut restricted,
        device.tenant,
        device.host,
        device.id,
        chrono::Utc::now(),
    )
    .unwrap()
}

/// Checks the serving binary with the same issued credential before and after a state change.
#[cfg(feature = "miniapp-distribution")]
async fn assert_approval_manifest(
    client: &reqwest::Client,
    origin: &str,
    manifest: &mp_server::repository::diesel_impl::manifest_token::IssuedManifestToken,
    status: StatusCode,
    code: i64,
) {
    let response = client
        .get(format!("{origin}/v1/dist/apps/alias_7200/manifest"))
        .query(&[("mt", manifest.token.expose())])
        .send()
        .await
        .unwrap();
    let actual = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        (actual, body["code"].as_i64()),
        (status, Some(code)),
        "{body}"
    );
    if status.is_success() {
        assert_eq!(body["data"]["appId"], "alias_7200");
    }
}

/// Processes the actual API-created job using the restricted worker and a real lease.
#[cfg(feature = "miniapp-distribution")]
async fn consume_approval_revocation(owner: &mut PgConnection, database_url: &str) {
    use mp_server::{
        db::DbPool,
        oauth_revocation::OAuthRevocationWorker,
        worker::{lease, SystemClock, Worker, WorkerCtx},
    };

    let role = format!("approval_worker_{}", Uuid::new_v4().simple());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_platform_app, mp_auth_worker TO {role};"
        ))
        .unwrap();
    let mut url = reqwest::Url::parse(database_url).unwrap();
    url.set_username(&role).unwrap();
    let pool = DbPool::builder()
        .max_size(2)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let worker = OAuthRevocationWorker::new(std::sync::Arc::new(SystemClock));
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        worker.name(),
        &role,
        Duration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let context = WorkerCtx {
        pool,
        name: worker.name(),
        domain: worker.domain(),
        holder: role,
        fencing,
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    assert_eq!(worker.tick(&context).await.unwrap(), 1);
    assert_eq!(worker.tick(&context).await.unwrap(), 0);
}

/// Verifies the committed, scoped effects after the original manifest credential serves again.
#[cfg(feature = "miniapp-distribution")]
fn assert_approval_effects(
    owner: &mut PgConnection,
    tenant: Uuid,
    expiry: chrono::DateTime<chrono::Utc>,
) {
    #[derive(QueryableByName)]
    struct Effects {
        #[diesel(sql_type = Jsonb)]
        receipt: Value,
    }
    let effects = diesel::sql_query(
        "SELECT jsonb_build_object(
           'refresh',(SELECT count(*) FROM mp_auth.refresh_family WHERE tenant_id=$1 AND state='revoked'),
           'access',(SELECT count(*) FROM mp_auth.access_token WHERE tenant_id=$1 AND revoked_at IS NOT NULL),
           'device',(SELECT count(*) FROM mp_auth.device_session WHERE tenant_id=$1 AND revoked_at IS NOT NULL),
           'manifest',(SELECT count(*) FROM mp_dist.manifest_token WHERE tenant_id=$1 AND expires_at=$2 AND revoked_at IS NULL),
           'r7_done',(SELECT count(*) FROM mp_auth.revocation_job WHERE tenant_id=$1 AND reason='tenant_suspended' AND state='done'),
           'inbox',(SELECT jsonb_agg(recipient_user_id ORDER BY recipient_user_id) FROM mp_notify.inbox_item
                    WHERE kind='tenant.suspended' AND params->>'tenant_id'=$1::text),
           'mail',(SELECT jsonb_agg(to_addr ORDER BY to_addr) FROM mp_notify.mail_queue
                   WHERE template='tenant.suspended' AND params->>'tenant_id'=$1::text),
           'webhooks',(SELECT jsonb_agg(jsonb_build_array(client_id,payload->>'listing') ORDER BY id)
                       FROM mp_notify.webhook_delivery WHERE tenant_id=$1 AND event='app.listing_changed')
         ) AS receipt",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<diesel::sql_types::Timestamptz, _>(expiry)
    .get_result::<Effects>(owner)
    .unwrap();
    assert_eq!(
        effects.receipt,
        json!({
            "refresh":1,"access":1,"device":1,"manifest":1,"r7_done":1,"inbox":[83,84],
            "mail":["approval-admin@fixture.invalid","staff@fixture.invalid"],
            "webhooks":[["approval-client","delisted"],["approval-client","listed"]]
        })
    );
}
