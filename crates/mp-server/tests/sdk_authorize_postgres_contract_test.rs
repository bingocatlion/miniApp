//! OAuth authorization codes issued to the device-bound SDK sub-client.
#![cfg(feature = "diesel-backend")]

#[path = "support/console_doubles.rs"]
mod console_doubles;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{test, web, App};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::Bool,
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use mp_server::{
    monitoring::{self, SystemMetrics},
    roles::Surface,
    surfaces::{self, device_session::DeviceSessionVerifier},
    worker::SystemClock,
};
use serde_json::{json, Value};
use uuid::Uuid;

#[cfg(feature = "redis-cache")]
use mp_server::{
    security::kms::LocalKmsEnvelope, services::tenant_key::TenantKeyService,
    surfaces::device_challenge::DeviceChallengeRuntime,
};

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

/// Parse an OAuth result while keeping failure details available to the test.
macro_rules! authorize {
    ($app:expr, $session:expr, $body:expr) => {{
        let response = test::call_service(
            $app,
            test::TestRequest::post()
                .uri("/oauth2/authorize")
                .insert_header(("Authorization", format!("Device {}", $session.expose())))
                .set_json(&$body)
                .to_request(),
        )
        .await;
        let status = response.status().as_u16();
        let body: Value = test::read_body_json(response).await;
        (status, body)
    }};
}

/// Submits the host decision against the device-bound consent reference.
#[cfg(feature = "redis-cache")]
macro_rules! decide_consent {
    ($app:expr, $session:expr, $reference:expr, $decision:expr, $scopes:expr) => {{
        test::call_service(
            $app,
            test::TestRequest::post()
                .uri("/oauth2/authorize:consent")
                .insert_header(("Authorization", format!("Device {}", $session.expose())))
                .set_json(json!({
                    "consent_ref": $reference, "decision": $decision, "granted_scopes": $scopes,
                }))
                .to_request(),
        )
        .await
    }};
}

/// PostgreSQL authority and fixtures for the production OAuth route chain.
struct Fixture {
    owner: PgConnection,
    tenant: Uuid,
    host: Uuid,
    user: Uuid,
    device: Uuid,
    miniapp: Uuid,
    client_id: String,
    session: OpaqueToken,
    pool: mp_server::db::DbPool,
    verifier: DeviceSessionVerifier,
}

/// Builds the restricted Auth connection and a consented mini-app on a native host.
fn fixture() -> Fixture {
    let url = pg_test_db::fresh_database_url("sdk_authorize");
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let user = Uuid::now_v7();
    let device = Uuid::now_v7();
    let miniapp = Uuid::now_v7();
    let org = Uuid::now_v7();
    let app_id = PublicIdKind::MiniApp.encode(miniapp.as_u128());
    let client_id = format!("{app_id}.sdk");
    let role = format!("sdk_authorize_{}", Uuid::new_v4().simple());
    let session = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let digest = hex::encode(session.hash());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_authorize_fixture';
             GRANT mp_auth_app TO {role};
             INSERT INTO public.tenants (id, name, domain)
                 VALUES ('{tenant}', 'SDK OAuth', 'sdk-authorize.example');
             INSERT INTO public.users (id, tenant_id, username, email, password_hash)
                 VALUES (541, '{tenant}', 'sdk-dev', 'sdk-dev@example.test', 'fixture');
             INSERT INTO mp_identity.host_app (id, tenant_id, host_ref, name, platforms, user_source)
                 VALUES ('{host}', '{tenant}', 'sdk-test-host', 'SDK OAuth', ARRAY['ios'], 'native');
             INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source)
                 VALUES ('{user}', '{tenant}', 'sdk-oauth-fixture-user', 'native');
             INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key, user_id)
                 VALUES ('{device}', '{tenant}', '{host}', decode(repeat('01',32),'hex'),
                         decode(repeat('02',32),'hex'), '{user}');
             INSERT INTO mp_auth.device_session (token_hash, tenant_id, device_key_id, user_id, expires_at)
                 VALUES (decode('{digest}', 'hex'), '{tenant}', '{device}', '{user}', now() + interval '1 hour');
             INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
                 VALUES ('{org}', '{tenant}', 'sdk-oauth-org', 'SDK OAuth', 541, 'active');
             INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name, state, approved_scopes)
                 VALUES ('{miniapp}', '{tenant}', '{org}', '{app_id}', 'SDK OAuth app', 'active', ARRAY['im.session']);
             INSERT INTO mp_release.miniapp_host_binding (tenant_id, miniapp_id, host_app_id, state)
                 VALUES ('{tenant}', '{miniapp}', '{host}', 'approved');
             INSERT INTO mp_auth.scope_catalog (scope, title_i18n, description_i18n, consent_required, tenant_disableable)
                 VALUES ('im.session', '{{}}', '{{}}', true, true) ON CONFLICT (scope) DO NOTHING;
             INSERT INTO mp_auth.consent (tenant_id, user_id, miniapp_id, scopes)
                 VALUES ('{tenant}', '{user}', '{miniapp}', ARRAY['im.session']);"
        ))
        .unwrap();

    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted
        .set_password(Some("local_authorize_fixture"))
        .unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(restricted.as_str()))
        .unwrap();
    Fixture {
        owner,
        tenant,
        host,
        user,
        device,
        miniapp,
        client_id,
        session,
        pool: pool.clone(),
        verifier: DeviceSessionVerifier::new(pool, Arc::new(SystemClock)),
    }
}

/// Exercises the same catalog route assembly as the Auth serving process.
macro_rules! oauth_app {
    ($verifier:expr $(, $runtime:expr)*) => {{
        test::init_service(
            App::new()
                .app_data(web::Data::new($verifier))
                .app_data(web::Data::new(SystemMetrics::default()))
                $(.app_data(web::Data::new($runtime)))*
                .configure(|cfg| {
                    surfaces::configure(
                        cfg,
                        &BTreeSet::from([Surface::OAuth, Surface::WellKnown, Surface::Open]),
                        &surfaces::SurfaceChains::offline(),
                        surfaces::mount_all,
                    );
                    monitoring::configure_with_path(cfg, "/metrics");
                }),
        )
        .await
    }};
}

/// Verifies that successful rotations and later revoked-token denials do not inflate reuse.
macro_rules! assert_refresh_alert_samples {
    ($app:expr, $invalid_grants:expr) => {{
        let body = test::call_and_read_body(
            $app,
            test::TestRequest::get().uri("/metrics").to_request(),
        )
        .await;
        let body = std::str::from_utf8(&body).unwrap();
        for expected in [
            "mp_oauth_refresh_reuse_total 1",
            r#"mp_oauth_token_failures_total{grant_type="refresh_token",error="reuse"} 1"#,
            r#"mp_oauth_token_failures_total{grant_type="refresh_token",error="invalid_scope"} 1"#,
            concat!(
                r#"mp_oauth_token_failures_total{grant_type="refresh_token",error="invalid_grant"} "#,
                $invalid_grants
            ),
        ] {
            assert!(body.lines().any(|line| line == expected), "missing {expected}");
        }
    }};
}

/// Provides a separate Redis namespace for a token-revocation route fixture.
#[cfg(feature = "redis-cache")]
async fn grant_cache() -> (
    mp_server::services::CredentialCacheInvalidator,
    mp_infra::cache::CacheConnection,
) {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::{monitoring::SystemMetrics, services::CredentialCacheInvalidator};

    let url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let namespace = format!("mp:grant-replay:{}:", Uuid::new_v4());
    let cache =
        CacheClient::open(&url, CacheKeyspace::new("test", Some(&namespace)).unwrap()).unwrap();
    let redis = cache.connect().await.unwrap();
    (
        CredentialCacheInvalidator::new(cache, Arc::new(SystemMetrics::default())),
        redis,
    )
}

/// Seeds the eviction test with the same key UserInfo uses for this issued bearer.
#[cfg(feature = "redis-cache")]
async fn seed_access_hint(redis: &mut mp_infra::cache::CacheConnection, grant: &Value) -> String {
    let token = grant["access_token"].as_str().unwrap();
    let digest = OpaqueToken::presented_hash(TokenPrefix::AccessToken, token).unwrap();
    let address = format!("mp:at:{}", hex::encode(digest));
    redis
        .set(&address, b"credential binding", Some(60))
        .await
        .unwrap();
    address
}

/// Reads key presence without triggering authenticator cleanup of a stale value.
#[cfg(feature = "redis-cache")]
async fn has_access_hint(redis: &mut mp_infra::cache::CacheConnection, address: &str) -> bool {
    redis
        .get::<Option<String>>(address)
        .await
        .unwrap()
        .is_some()
}

const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const DEVELOPER_SECRET: &str = "local-fixture-client-credential";
const DEVELOPER_ISSUER: &str = "developer-auth.fixture.invalid";
const DEVELOPER_REDIRECT: &str = "https://local-client.fixture.invalid/callback";

/// Configures real issuer authority, a scoped user bearer and an isolated KMS key.
fn userinfo_fixture() -> (
    Fixture,
    OpaqueToken,
    mp_server::services::tenant_key::TenantKeyService,
    tempfile::TempDir,
) {
    use mp_server::{security::kms::LocalKmsEnvelope, services::tenant_key::TenantKeyService};
    let mut fixture = fixture();
    let Fixture {
        owner,
        tenant,
        user,
        miniapp,
        client_id,
        pool,
        ..
    } = &mut fixture;
    let developer = client_id.strip_suffix(".sdk").unwrap();
    let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let digest = hex::encode(access.hash());
    let tenant_ref = PublicIdKind::Tenant.encode(tenant.as_u128());
    register_developer_client(owner, *tenant, *miniapp, developer, "client_secret_post");
    owner
        .batch_execute(&format!(
            "UPDATE public.tenants SET tenant_ref = '{tenant_ref}' WHERE id = '{tenant}';
         UPDATE mp_miniapp.miniapp SET approved_scopes = ARRAY['profile','phone','email','unionid']
          WHERE id = '{miniapp}';
         UPDATE mp_auth.mp_user SET nickname = 'Fixture profile', locale = 'en',
           avatar_url = 'https://assets.fixture.invalid/avatar', email = 'fixture@example.test',
           phone_e164 = '+12025550123' WHERE id = '{user}';
         INSERT INTO mp_auth.scope_catalog
            (scope,title_i18n,description_i18n,consent_required,tenant_disableable)
         VALUES ('profile','{{}}','{{}}',true,true),
                ('unionid','{{}}','{{}}',true,true) ON CONFLICT (scope) DO NOTHING;
         UPDATE mp_auth.consent SET scopes = ARRAY['im.session','profile','unionid']
         WHERE tenant_id = '{tenant}' AND miniapp_id = '{miniapp}' AND user_id = '{user}';
         INSERT INTO mp_auth.scope_catalog
            (scope,title_i18n,description_i18n,consent_required,tenant_disableable,reconfirm_each_time)
         VALUES ('phone','{{}}','{{}}',true,true,true),
                ('email','{{}}','{{}}',true,true,true) ON CONFLICT (scope) DO NOTHING;
         INSERT INTO mp_auth.access_token
             (token_hash,tenant_id,kind,user_id,client_id,scopes,expires_at)
         VALUES (decode('{digest}','hex'),'{tenant}','user','{user}','{developer}',
                 ARRAY['openid','profile'], now() + interval '10 minutes');"
        ))
        .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let wrapping_key = keys.path().join("wrap-key");
    std::fs::write(&wrapping_key, [0x29; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &wrapping_key).unwrap());
    let tenant_keys = TenantKeyService::new(pool.clone(), kms, "local:userinfo-test");
    (fixture, access, tenant_keys, keys)
}

/// Builds UserInfo requests without sending a cookie or accepting a caller-selected user.
fn userinfo_request(host: &str, token: &OpaqueToken) -> test::TestRequest {
    test::TestRequest::get()
        .uri("/oauth2/userinfo")
        .insert_header(("Host", host))
        .insert_header(("Authorization", format!("Bearer {}", token.expose())))
}

/// Lists only this app in SDK view, and only this user in the host account view.
#[actix_web::test]
async fn should_scope_authorizations_to_the_sdk_user_and_requested_view() {
    use mp_server::{pagination::CursorCodec, surfaces::oauth_jwks::JwksRuntime};

    let (fixture, developer, keys, _kms) = userinfo_fixture();
    let Fixture {
        mut owner,
        tenant,
        user,
        miniapp,
        client_id,
        session,
        verifier,
        pool,
        ..
    } = fixture;
    let other_app = Uuid::now_v7();
    let other_user = Uuid::now_v7();
    let own_ref = client_id.strip_suffix(".sdk").unwrap();
    let other_ref = PublicIdKind::MiniApp.encode(other_app.as_u128());
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.scope_catalog (scope,title_i18n,description_i18n,consent_required,tenant_disableable)
            VALUES ('openid','{{}}','{{}}',false,false) ON CONFLICT (scope) DO NOTHING;
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state)
            SELECT '{other_app}',tenant_id,org_id,'{other_ref}','Second fixture app','active' FROM mp_miniapp.miniapp WHERE id='{miniapp}';
         INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source)
            VALUES ('{other_user}','{tenant}','sdk-unrelated-fixture-user','native');
         INSERT INTO mp_auth.consent (tenant_id,user_id,miniapp_id,scopes,granted_at)
            VALUES ('{tenant}','{user}','{other_app}',ARRAY['openid'],now() + interval '1 second'),
              ('{tenant}','{other_user}','{miniapp}',ARRAY['phone'],now() + interval '2 seconds');"
    )).unwrap();
    let app = oauth_app!(
        verifier,
        keys,
        JwksRuntime::new(pool, Arc::new(SystemClock), None),
        CursorCodec::from_server_secret(b"authorization pagination fixture")
    );
    let (status, grant) = authorize!(
        &app,
        session,
        json!({"client_id": client_id, "scope": "openid", "prompt": "none",
               "code_challenge": CHALLENGE, "code_challenge_method": "S256"})
    );
    assert_eq!(status, 200);
    let code = grant["data"]["code"].as_str().unwrap();
    let receipt =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    assert_eq!(receipt.status(), 200);
    let receipt: Value = test::read_body_json(receipt).await;
    let sdk = receipt["access_token"].as_str().unwrap();
    let request = |uri: &str, token: &str| {
        test::TestRequest::get()
            .uri(uri)
            .insert_header(("Host", DEVELOPER_ISSUER))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };
    let response = test::call_service(&app, request("/v1/open/authorizations?view=app", sdk)).await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    let body: Value = test::read_body_json(response).await;
    let own = body["data"]["items"].as_array().unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0]["app_id"], own_ref);
    assert_eq!(
        own[0]["scopes"],
        json!(["im.session", "profile", "unionid"])
    );

    let response = test::call_service(&app, request("/v1/open/authorizations?limit=1", sdk)).await;
    assert_eq!(response.status(), 200);
    let first: Value = test::read_body_json(response).await;
    assert_eq!(first["data"]["items"][0]["app_id"], other_ref);
    let cursor = first["data"]["next_cursor"].as_str().unwrap();
    let url = format!("/v1/open/authorizations?limit=1&cursor={cursor}");
    let second: Value = test::call_and_read_body_json(&app, request(&url, sdk)).await;
    assert_eq!(second["data"]["items"][0]["app_id"], own_ref);
    assert_eq!(second["data"]["next_cursor"], Value::Null);
    let other_view = format!("/v1/open/authorizations?view=app&cursor={cursor}");
    let invalid: Value = test::call_and_read_body_json(&app, request(&other_view, sdk)).await;
    assert_eq!(invalid["code"], 1004);

    let wrong: Value =
        test::call_and_read_body_json(&app, request("/v1/open/authorizations", developer.expose()))
            .await;
    assert_eq!(wrong["code"], 1103);

    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.consent SET revoked_at = now()
             WHERE tenant_id = '{tenant}' AND user_id = '{user}' AND miniapp_id = '{other_app}';"
        ))
        .unwrap();
    let after_revoke: Value =
        test::call_and_read_body_json(&app, request("/v1/open/authorizations", sdk)).await;
    let active = after_revoke["data"]["items"].as_array().unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["app_id"], own_ref);
}

/// Revokes the authorized app's SDK and developer credentials in the webhook transaction.
#[actix_web::test]
async fn should_revoke_one_app_authorization_and_keep_unrelated_credentials() {
    use mp_server::surfaces::oauth_jwks::JwksRuntime;
    #[cfg(feature = "redis-cache")]
    use {
        mp_infra::cache::{CacheClient, CacheKeyspace},
        mp_server::{monitoring::SystemMetrics, services::CredentialCacheInvalidator},
    };

    let (fixture, developer, keys, _kms) = userinfo_fixture();
    let Fixture {
        mut owner,
        tenant,
        user,
        device,
        miniapp,
        client_id,
        session,
        verifier,
        pool,
        ..
    } = fixture;
    let consent = Uuid::now_v7();
    let developer_id = client_id.strip_suffix(".sdk").unwrap();
    let other_app = Uuid::now_v7();
    let other_ref = PublicIdKind::MiniApp.encode(other_app.as_u128());
    let account = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let account_digest = hex::encode(account.hash());
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.scope_catalog (scope,title_i18n,description_i18n,consent_required,tenant_disableable)
          VALUES ('openid','{{}}','{{}}',false,false) ON CONFLICT (scope) DO NOTHING;
         UPDATE mp_auth.consent SET id = '{consent}' WHERE tenant_id = '{tenant}' AND user_id = '{user}' AND miniapp_id = '{miniapp}';
         INSERT INTO mp_auth.openid_mapping (user_id,miniapp_id,openid) VALUES ('{user}','{miniapp}','o_r1_fixture');
         UPDATE mp_auth.oauth_client SET webhook_url = 'https://webhook.fixture.invalid/consent', webhook_events = ARRAY['authorization.revoked']
          WHERE tenant_id = '{tenant}' AND client_id = '{developer_id}';
         INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id)
          VALUES ('{tenant}','{miniapp}','sandbox','{developer_id}.sandbox');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state)
          SELECT '{other_app}',tenant_id,org_id,'{other_ref}','Unaffected app','active' FROM mp_miniapp.miniapp WHERE id='{miniapp}';
         INSERT INTO mp_auth.access_token (token_hash,tenant_id,kind,user_id,client_id,scopes,expires_at)
          VALUES (decode('{account_digest}','hex'),'{tenant}','user','{user}','{other_ref}.sdk',ARRAY['openid'],now() + interval '10 minutes');
         INSERT INTO mp_auth.refresh_family (tenant_id,user_id,client_id,device_key_id,absolute_expires_at)
          SELECT '{tenant}','{user}',clients.client_id,'{device}',now() + interval '20 minutes'
           FROM unnest(ARRAY['{developer_id}', '{developer_id}.sandbox', '{client_id}', '{other_ref}.sdk']) clients(client_id);
         CREATE FUNCTION mp_notify.fixture_fail_r1_webhook() RETURNS trigger LANGUAGE plpgsql AS
           $$ BEGIN RAISE EXCEPTION 'fixture R1 webhook rejection'; END $$;
         CREATE TRIGGER fixture_fail_r1_webhook BEFORE INSERT ON mp_notify.webhook_delivery
           FOR EACH ROW WHEN (NEW.event = 'authorization.revoked') EXECUTE FUNCTION mp_notify.fixture_fail_r1_webhook();"
    )).unwrap();
    let runtime = JwksRuntime::new(pool, Arc::new(SystemClock), None);
    #[cfg(feature = "redis-cache")]
    let (app, mut redis) = {
        let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let keyspace =
            CacheKeyspace::new("test", Some(&format!("mp:r1-at:{}:", Uuid::new_v4()))).unwrap();
        let cache = CacheClient::open(&redis_url, keyspace).unwrap();
        let redis = cache.connect().await.unwrap();
        let invalidator =
            CredentialCacheInvalidator::new(cache, Arc::new(SystemMetrics::default()));
        (oauth_app!(verifier, keys, runtime, invalidator), redis)
    };
    #[cfg(not(feature = "redis-cache"))]
    let app = oauth_app!(verifier, keys, runtime);
    let authorization = json!({"client_id": client_id, "scope": "openid", "prompt": "none",
        "code_challenge": CHALLENGE, "code_challenge_method": "S256"});
    let (status, grant) = authorize!(&app, session, authorization);
    assert_eq!(status, 200);
    let code = grant["data"]["code"].as_str().unwrap();
    let tokens =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    assert_eq!(tokens.status(), 200);
    let tokens: Value = test::read_body_json(tokens).await;
    let sdk = tokens["access_token"].as_str().unwrap();
    #[cfg(feature = "redis-cache")]
    let (addresses, saved_developer_hint) = {
        let sdk_digest = OpaqueToken::presented_hash(TokenPrefix::AccessToken, sdk).unwrap();
        let addresses = [sdk_digest, developer.hash(), account.hash()]
            .map(|digest| format!("mp:at:{}", hex::encode(digest)));
        owner
            .batch_execute(&format!(
                "UPDATE mp_auth.access_token SET expires_at = now() + interval '30 seconds'
             WHERE token_hash = decode('{}', 'hex')",
                hex::encode(developer.hash())
            ))
            .unwrap();
        for (token, address) in [sdk, developer.expose(), account.expose()]
            .into_iter()
            .zip(&addresses)
        {
            let response = test::call_service(
                &app,
                test::TestRequest::get()
                    .uri("/oauth2/userinfo")
                    .insert_header(("Host", DEVELOPER_ISSUER))
                    .insert_header(("Authorization", format!("Bearer {token}")))
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), 200);
            let binding = redis
                .get_expiring::<Vec<u8>>(address)
                .await
                .unwrap()
                .expect("successful UserInfo must cache an active access-token binding");
            let ttl_ms = binding.1 - chrono::Utc::now().timestamp_millis();
            let max_ttl = if token == developer.expose() {
                30_000
            } else {
                60_000
            };
            assert!((1..=max_ttl).contains(&ttl_ms));
            assert!(!binding
                .0
                .windows(token.len())
                .any(|window| window == token.as_bytes()));
        }
        let saved = redis.get::<Vec<u8>>(&addresses[1]).await.unwrap();
        redis.set(&addresses[1], &saved, Some(10)).await.unwrap();
        let (_, deadline) = redis
            .get_expiring::<Vec<u8>>(&addresses[1])
            .await
            .unwrap()
            .unwrap();
        let hot = test::call_service(
            &app,
            userinfo_request(DEVELOPER_ISSUER, &developer).to_request(),
        )
        .await;
        assert_eq!(hot.status(), 200);
        let (_, still_due) = redis
            .get_expiring::<Vec<u8>>(&addresses[1])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            still_due, deadline,
            "a confirmed access-token hint must keep its original TTL"
        );
        (addresses, saved)
    };
    let (status, pending) = authorize!(&app, session, authorization);
    assert_eq!(status, 200);
    let pending_code = pending["data"]["code"].as_str().unwrap();
    let path = format!("/v1/open/authorizations/{consent}");
    let request = |token: &str, query: &str| {
        test::TestRequest::delete()
            .uri(&format!("{path}{query}"))
            .insert_header(("Host", DEVELOPER_ISSUER))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };
    let failure = test::call_service(&app, request(sdk, "?view=app")).await;
    assert_eq!(failure.status(), 503);
    #[cfg(feature = "redis-cache")]
    for address in &addresses {
        assert!(
            redis
                .get::<Option<Vec<u8>>>(address)
                .await
                .unwrap()
                .is_some(),
            "R1 webhook rollback must keep the cached access tokens"
        );
    }
    let unchanged: Value = test::call_and_read_body_json(
        &app,
        test::TestRequest::get()
            .uri("/oauth2/userinfo")
            .insert_header(("Host", DEVELOPER_ISSUER))
            .insert_header(("Authorization", format!("Bearer {sdk}")))
            .to_request(),
    )
    .await;
    assert!(unchanged["sub"].as_str().is_some());
    owner
        .batch_execute("DROP TRIGGER fixture_fail_r1_webhook ON mp_notify.webhook_delivery")
        .unwrap();
    let cross_app = test::call_service(&app, request(account.expose(), "")).await;
    assert_eq!(cross_app.status(), 404);
    let account_view = test::call_service(&app, request(account.expose(), "?view=account")).await;
    assert_eq!(account_view.status(), 403);
    let denied = test::call_service(&app, request(developer.expose(), "?view=app")).await;
    assert_eq!(denied.status(), 403);
    let (first, second) = tokio::join!(
        test::call_service(&app, request(sdk, "?view=app")),
        test::call_service(&app, request(sdk, "")),
    );
    let mut statuses = [first.status().as_u16(), second.status().as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 401]);
    #[cfg(feature = "redis-cache")]
    {
        for address in &addresses[..2] {
            assert!(
                redis
                    .get::<Option<Vec<u8>>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "R1 must evict both SDK and developer access tokens before returning"
            );
        }
        assert!(
            redis
                .get::<Option<Vec<u8>>>(&addresses[2])
                .await
                .unwrap()
                .is_some(),
            "R1 must retain the unaffected application's access token"
        );
        redis
            .set(&addresses[1], &saved_developer_hint, Some(30))
            .await
            .unwrap();
    }
    let replay = test::call_service(
        &app,
        token_request(&session, &client_id, pending_code, VERIFIER),
    )
    .await;
    assert_eq!(replay.status(), 400);
    let replay: Value = test::read_body_json(replay).await;
    assert_eq!(replay["error"], "invalid_grant");
    assert_eq!(
        test::call_service(
            &app,
            userinfo_request(DEVELOPER_ISSUER, &account).to_request()
        )
        .await
        .status(),
        200
    );
    let revoked: Value = test::call_and_read_body_json(
        &app,
        userinfo_request(DEVELOPER_ISSUER, &developer).to_request(),
    )
    .await;
    assert_eq!(revoked["code"], 3414);
    #[cfg(feature = "redis-cache")]
    assert!(
        redis
            .get::<Option<Vec<u8>>>(&addresses[1])
            .await
            .unwrap()
            .is_none(),
        "live authorization must discard a reinserted hint for a revoked token"
    );
    let state = diesel::sql_query(format!(
        "SELECT EXISTS (SELECT FROM mp_auth.consent WHERE id='{consent}' AND revoked_at IS NOT NULL AND revoked_by='user')
          AND (SELECT count(*) FROM mp_auth.authorization_code WHERE tenant_id='{tenant}' AND user_id='{user}' AND state='expired') = 1
          AND (SELECT count(*) FROM mp_auth.refresh_family WHERE tenant_id='{tenant}' AND user_id='{user}' AND state='revoked') = 3
          AND (SELECT count(*) FROM mp_auth.access_token WHERE tenant_id='{tenant}' AND user_id='{user}' AND revoked_at IS NOT NULL) = 2
          AND (SELECT count(*) FROM mp_auth.revocation_job WHERE tenant_id='{tenant}' AND reason='consent_revoked' AND state='done') = 1
          AND (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id='{tenant}' AND event='authorization.revoked'
               AND payload->>'reason'='user_revoked' AND payload->>'openid'='o_r1_fixture') = 1 AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(state.ok);
}

/// Exercises a tenant administrator's R1 action and its audit transaction through the console surface.
#[actix_web::test]
async fn should_list_and_revoke_tenant_user_authorizations_with_atomic_audit() {
    use casbin::{CoreApi, DefaultModel, Enforcer, MemoryAdapter, MgmtApi, RbacApi};
    use mp_contract::{MethodSpec, TenantUsersAuthorizationsList, TenantUsersAuthorizationsRevoke};
    use mp_server::{
        middleware::RequestIdMiddleware,
        surfaces::{
            console::ConsolePrincipal, oauth_jwks::JwksRuntime, tenancy::PgTenantDirectory,
        },
    };
    #[cfg(feature = "redis-cache")]
    use {
        mp_infra::cache::{CacheClient, CacheKeyspace},
        mp_server::{monitoring::SystemMetrics, services::CredentialCacheInvalidator},
    };

    let (fixture, developer, keys, _kms) = userinfo_fixture();
    let Fixture {
        mut owner,
        tenant,
        user,
        miniapp,
        client_id,
        verifier,
        pool,
        ..
    } = fixture;
    let other_tenant = Uuid::now_v7();
    let other_user = Uuid::now_v7();
    let other_app = Uuid::now_v7();
    let other_app_ref = PublicIdKind::MiniApp.encode(other_app.as_u128());
    let user_ref = PublicIdKind::EndUser.encode(user.as_u128());
    let other_user_ref = PublicIdKind::EndUser.encode(other_user.as_u128());
    let consent = Uuid::now_v7();
    let other_consent = Uuid::now_v7();
    let developer_id = client_id.strip_suffix(".sdk").unwrap();
    let request_id = Uuid::now_v7();
    owner.batch_execute(&format!(
        "UPDATE mp_auth.mp_user SET user_ref='{user_ref}' WHERE tenant_id='{tenant}' AND id='{user}';
         INSERT INTO public.tenants (id,name,domain) VALUES ('{other_tenant}','Another tenant','another.example.invalid');
         INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source)
          VALUES ('{other_user}','{tenant}','{other_user_ref}','native');
         UPDATE mp_auth.consent SET id='{consent}',created_at=now()
          WHERE tenant_id='{tenant}' AND user_id='{user}' AND miniapp_id='{miniapp}';
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state)
          SELECT '{other_app}',tenant_id,org_id,'{other_app_ref}','Other grant','active'
          FROM mp_miniapp.miniapp WHERE id='{miniapp}';
         INSERT INTO mp_auth.consent (id,tenant_id,user_id,miniapp_id,scopes,created_at)
          VALUES ('{other_consent}','{tenant}','{user}','{other_app}',ARRAY['profile'],now()-interval '1 day');
         INSERT INTO mp_auth.openid_mapping (user_id,miniapp_id,openid)
          VALUES ('{user}','{miniapp}','o_tenant_r1_fixture');
         UPDATE mp_auth.oauth_client SET webhook_url='https://webhook.fixture.invalid/consent',
          webhook_events=ARRAY['authorization.revoked'] WHERE tenant_id='{tenant}' AND client_id='{developer_id}';
         CREATE FUNCTION mp_audit.fixture_fail_tenant_r1() RETURNS trigger LANGUAGE plpgsql AS
          $$ BEGIN RAISE EXCEPTION 'fixture audit rejection'; END $$;
         CREATE TRIGGER fixture_fail_tenant_r1 BEFORE INSERT ON mp_audit.audit_log
          FOR EACH ROW WHEN (NEW.action='tenant.users.authorizations.revoke')
          EXECUTE FUNCTION mp_audit.fixture_fail_tenant_r1();"
    )).unwrap();

    let model = DefaultModel::from_str(include_str!("../casbin/model.conf"))
        .await
        .unwrap();
    let mut enforcer = Enforcer::new(model, MemoryAdapter::default())
        .await
        .unwrap();
    for (domain, admin) in [(tenant, 541), (other_tenant, 542)] {
        let domain = domain.to_string();
        enforcer
            .add_role_for_user(&format!("u:{admin}"), "tenant_admin", Some(&domain))
            .await
            .unwrap();
        for method in [
            TenantUsersAuthorizationsList::ID,
            TenantUsersAuthorizationsRevoke::ID,
        ] {
            enforcer
                .add_policy(vec![
                    "tenant_admin".into(),
                    domain.clone(),
                    method.into(),
                    "call".into(),
                ])
                .await
                .unwrap();
        }
    }
    let mut chains = surfaces::SurfaceChains::offline();
    chains.console.verifier = Arc::new(console_doubles::TokenTable(
        [
            ("tenant-admin", tenant, 541, "mp-tenant"),
            ("outsider", other_tenant, 542, "mp-tenant"),
            ("reviewer", tenant, 543, "mp-tenant"),
            ("developer", tenant, 541, "mp-dev"),
        ]
        .into_iter()
        .map(|(token, tenant_id, user_id, aud)| {
            (
                token,
                ConsolePrincipal {
                    tenant_id,
                    user_id,
                    aud: aud.into(),
                    mfa_restricted: false,
                    identity: None,
                    locale: None,
                },
            )
        })
        .collect(),
    ));
    chains.console.tenants = Arc::new(PgTenantDirectory::new(pool.clone()));
    chains.console.permissions = Arc::new(Arc::new(tokio::sync::RwLock::new(enforcer)));
    chains.idempotency = Some(Arc::new(mp_server::idempotency::IdempotencyDeps::new(
        Arc::new(mp_server::idempotency::store::PgIdempotencyStore::new(
            pool.clone(),
        )),
        b"tenant R1 fixture",
    )));
    let app = App::new();
    #[cfg(feature = "redis-cache")]
    let (app, mut redis, address) = {
        let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let keyspace = CacheKeyspace::new(
            "test",
            Some(&format!("mp:tenant-r1-at:{}:", Uuid::new_v4())),
        )
        .unwrap();
        let cache = CacheClient::open(&redis_url, keyspace).unwrap();
        let redis = cache.connect().await.unwrap();
        let invalidator =
            CredentialCacheInvalidator::new(cache, Arc::new(SystemMetrics::default()));
        (
            app.app_data(web::Data::new(invalidator)),
            redis,
            format!("mp:at:{}", hex::encode(developer.hash())),
        )
    };
    let app = test::init_service(
        app.app_data(web::Data::new(pool.clone()))
            .app_data(web::Data::new(verifier))
            .app_data(web::Data::new(JwksRuntime::new(
                pool,
                Arc::new(SystemClock),
                None,
            )))
            .app_data(web::Data::new(keys))
            .wrap(RequestIdMiddleware)
            .configure(mp_server::api::configure)
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::Console, Surface::OAuth]),
                    &chains,
                    surfaces::mount_all,
                )
            }),
    )
    .await;

    let legacy = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/api/v1/permissions/resources")
            .to_request(),
    )
    .await;
    assert_eq!(legacy.status().as_u16(), 401);

    let path = |user: &str| format!("/api/v1/tenant/users/{user}/authorizations");
    let list = |token: &str, user: &str, query: &str| {
        test::TestRequest::get()
            .uri(&format!("{}{query}", path(user)))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .insert_header(("X-Tenant-Id", tenant.to_string()))
            .to_request()
    };
    let revoke = |token: &str, user: &str| {
        test::TestRequest::delete()
            .uri(&format!("{}/{consent}", path(user)))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .insert_header(("X-Tenant-Id", tenant.to_string()))
            .insert_header(("X-Request-Id", request_id.to_string()))
            .to_request()
    };
    let first = test::call_service(&app, list("tenant-admin", &user_ref, "?page_size=1")).await;
    assert!(first.response().error().is_none());
    let status = first.status().as_u16();
    let headers = first.headers().clone();
    let body = test::read_body(first).await;
    assert_eq!(
        status,
        200,
        "{headers:?}: {}",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
    let first: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(first["pagination"]["total"], 2);
    assert_eq!(first["data"][0]["id"], consent.to_string());
    assert_eq!(first["data"][0]["app_id"], developer_id);
    assert_eq!(
        first["data"][0]["scopes"],
        json!(["im.session", "profile", "unionid"])
    );
    assert!(!first.to_string().contains(&user.to_string()));
    let oldest: Value = test::call_and_read_body_json(
        &app,
        list(
            "tenant-admin",
            &user_ref,
            "?page_size=1&sort=created_at%3Aasc",
        ),
    )
    .await;
    assert_eq!(oldest["data"][0]["id"], other_consent.to_string());
    let past_end: Value =
        test::call_and_read_body_json(&app, list("tenant-admin", &user_ref, "?page_size=1&page=3"))
            .await;
    assert_eq!(past_end["data"], json!([]));
    assert_eq!(past_end["pagination"]["total"], 2);

    for (token, subject, status) in [
        ("developer", user_ref.as_str(), 401),
        ("reviewer", user_ref.as_str(), 403),
        ("outsider", user_ref.as_str(), 404),
        ("tenant-admin", other_user_ref.as_str(), 404),
    ] {
        assert_eq!(
            test::call_service(&app, revoke(token, subject))
                .await
                .status()
                .as_u16(),
            status
        );
    }
    assert_eq!(
        test::call_service(&app, list("outsider", &user_ref, ""))
            .await
            .status()
            .as_u16(),
        404
    );
    let userinfo = || userinfo_request(DEVELOPER_ISSUER, &developer).to_request();
    #[cfg(feature = "redis-cache")]
    {
        assert_eq!(
            test::call_service(&app, userinfo()).await.status().as_u16(),
            200
        );
        assert!(redis
            .get::<Option<Vec<u8>>>(&address)
            .await
            .unwrap()
            .is_some());
    }
    assert_eq!(
        test::call_service(&app, revoke("tenant-admin", &user_ref))
            .await
            .status()
            .as_u16(),
        503
    );
    #[cfg(feature = "redis-cache")]
    assert!(
        redis
            .get::<Option<Vec<u8>>>(&address)
            .await
            .unwrap()
            .is_some(),
        "tenant consent revocation must retain access caching after audit rollback"
    );
    assert_eq!(
        test::call_service(&app, userinfo()).await.status().as_u16(),
        200
    );
    owner
        .batch_execute("DROP TRIGGER fixture_fail_tenant_r1 ON mp_audit.audit_log")
        .unwrap();

    let first = test::call_service(&app, revoke("tenant-admin", &user_ref)).await;
    assert_eq!(first.status().as_u16(), 200);
    assert!(!first.headers().contains_key("x-idempotent-replay"));
    #[cfg(feature = "redis-cache")]
    assert!(
        redis
            .get::<Option<Vec<u8>>>(&address)
            .await
            .unwrap()
            .is_none(),
        "tenant R1 must evict the access token after committing its audit and replay record"
    );
    let first: Value = test::read_body_json(first).await;
    assert_eq!(first["data"], json!({}));
    let replay = test::call_service(&app, revoke("tenant-admin", &user_ref)).await;
    assert_eq!(replay.status().as_u16(), 200);
    assert_eq!(replay.headers().get("x-idempotent-replay").unwrap(), "true");
    assert_eq!(test::read_body_json::<Value, _>(replay).await, first);
    let duplicate = test::TestRequest::delete()
        .uri(&format!("{}/{consent}", path(&user_ref)))
        .insert_header(("Authorization", "Bearer tenant-admin"))
        .to_request();
    assert_eq!(
        test::call_service(&app, duplicate).await.status().as_u16(),
        200
    );
    let current: Value =
        test::call_and_read_body_json(&app, list("tenant-admin", &user_ref, "")).await;
    assert_eq!(current["pagination"]["total"], 1);
    assert_eq!(current["data"][0]["id"], other_consent.to_string());
    let denied: Value = test::call_and_read_body_json(&app, userinfo()).await;
    assert_eq!(denied["code"], 3414);
    let state = diesel::sql_query(format!(
        "SELECT EXISTS (SELECT FROM mp_auth.consent WHERE id='{consent}' AND revoked_at IS NOT NULL AND revoked_by='tenant')
          AND (SELECT count(*) FROM mp_auth.revocation_job WHERE tenant_id='{tenant}' AND reason='consent_revoked' AND state='done') = 1
          AND (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id='{tenant}' AND event='authorization.revoked'
               AND payload->>'reason'='tenant_revoked' AND payload->>'openid'='o_tenant_r1_fixture') = 1
          AND (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id='{tenant}' AND surface='tenant'
               AND action='tenant.users.authorizations.revoke' AND actor_id='541' AND resource_ref='{consent}'
               AND request_id='{request_id}' AND before->>'state'='active' AND after->>'state'='revoked'
               AND after->>'user_ref'='{user_ref}') = 1 AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(state.ok);
}

/// Uses the bearer application scope to reveal profile fields without contact details.
#[actix_web::test]
async fn should_return_pairwise_userinfo_with_only_the_bearers_profile_fields() {
    use mp_server::surfaces::oauth_jwks::JwksRuntime;

    let (fixture, access, keys, _kms) = userinfo_fixture();
    let Fixture {
        mut owner,
        tenant,
        user,
        verifier,
        pool,
        ..
    } = fixture;
    let app = oauth_app!(
        verifier,
        keys,
        JwksRuntime::new(pool, Arc::new(SystemClock), None)
    );
    let response = test::call_service(
        &app,
        userinfo_request(DEVELOPER_ISSUER, &access).to_request(),
    )
    .await;
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    let body: Value = test::read_body_json(response).await;
    let subject = body["sub"].as_str().unwrap();
    assert_ne!(subject, user.to_string());
    assert_eq!(
        body,
        json!({
            "sub": subject, "name": "Fixture profile",
            "picture": "https://assets.fixture.invalid/avatar", "locale": "en"
        })
    );
    assert!(diesel::sql_query(
        "SELECT count(*) = 0 AS ok FROM mp_audit.audit_log WHERE tenant_id = $1 AND action = 'pii.reveal'",
    ).bind::<diesel::sql_types::Uuid, _>(tenant).get_result::<Check>(&mut owner).unwrap().ok);

    let other = Uuid::now_v7();
    let other_issuer = "other-tenant.fixture.invalid";
    owner.batch_execute(&format!(
        "INSERT INTO public.tenants (id,name,domain) VALUES ('{other}','Other tenant','other-tenant');
         INSERT INTO mp_saas.tenant_domain (tenant_id,domain,kind,state,verify_token)
         VALUES ('{other}','{other_issuer}','auth_issuer','active','local-issuer-fixture');"
    )).unwrap();
    let response =
        test::call_service(&app, userinfo_request(other_issuer, &access).to_request()).await;
    assert_eq!(response.status(), 401);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 3414);
}

/// Audits contact disclosure without putting contact values in the audit log.
#[actix_web::test]
async fn should_audit_userinfo_contacts_and_stop_disclosing_after_revocation() {
    use mp_server::surfaces::oauth_jwks::JwksRuntime;

    let (fixture, access, keys, _kms) = userinfo_fixture();
    let Fixture {
        mut owner,
        tenant,
        verifier,
        pool,
        ..
    } = fixture;
    let app = oauth_app!(
        verifier,
        keys,
        JwksRuntime::new(pool, Arc::new(SystemClock), None)
    );
    let digest = hex::encode(access.hash());
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.access_token SET scopes = ARRAY['openid','phone','email','unionid']
         WHERE tenant_id = '{tenant}' AND token_hash = decode('{digest}','hex');"
        ))
        .unwrap();
    let response = test::call_service(
        &app,
        userinfo_request(DEVELOPER_ISSUER, &access).to_request(),
    )
    .await;
    assert_eq!(response.status(), 200);
    let claims: Value = test::read_body_json(response).await;
    assert_eq!(claims["phone_number"], "+12025550123");
    assert_eq!(claims["email"], "fixture@example.test");
    assert!(claims["unionid"].is_string());
    assert!(claims.get("name").is_none());
    let audited = || {
        diesel::sql_query(
        "SELECT count(*) = 1 AND bool_and(after = '{\"fields\":[\"phone_number\",\"email\"]}'::jsonb) AS ok
         FROM mp_audit.audit_log WHERE tenant_id = $1 AND action = 'pii.reveal'",
    ).bind::<diesel::sql_types::Uuid, _>(tenant)
    };
    assert!(audited().get_result::<Check>(&mut owner).unwrap().ok);

    owner
        .batch_execute(
            "CREATE FUNCTION mp_audit.fail_userinfo_fixture_audit() RETURNS trigger
         LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.action = 'pii.reveal' THEN RAISE EXCEPTION 'fixture audit unavailable'; END IF;
           RETURN NEW;
         END $$;
         CREATE TRIGGER fail_userinfo_fixture_audit BEFORE INSERT ON mp_audit.audit_log
         FOR EACH ROW EXECUTE FUNCTION mp_audit.fail_userinfo_fixture_audit();",
        )
        .unwrap();
    let response = test::call_service(
        &app,
        userinfo_request(DEVELOPER_ISSUER, &access).to_request(),
    )
    .await;
    assert_eq!(response.status(), 503);
    let body: Value = test::read_body_json(response).await;
    assert!(body.get("phone_number").is_none() && body.get("email").is_none());
    assert!(audited().get_result::<Check>(&mut owner).unwrap().ok);

    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.access_token SET expires_at = now()
         WHERE tenant_id = '{tenant}' AND token_hash = decode('{digest}','hex');"
        ))
        .unwrap();
    let response = test::call_service(
        &app,
        userinfo_request(DEVELOPER_ISSUER, &access).to_request(),
    )
    .await;
    assert_eq!(response.status(), 401);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 1101);
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.access_token SET revoked_at = now()
         WHERE tenant_id = '{tenant}' AND token_hash = decode('{digest}','hex');"
        ))
        .unwrap();
    let response = test::call_service(
        &app,
        userinfo_request(DEVELOPER_ISSUER, &access).to_request(),
    )
    .await;
    assert_eq!(response.status(), 401);
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 3414);
    assert!(audited().get_result::<Check>(&mut owner).unwrap().ok);
}

/// Runs the real browser worker against production OAuth handlers and restricted PG/Redis fixtures.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
#[ignore = "requires installed Chrome and local Dimina/WASM artifact paths"]
async fn should_complete_developer_authorization_through_the_real_web_worker() {
    use actix_web::HttpServer;
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::surfaces::oauth_jwks::JwksRuntime;
    use std::{net::TcpListener, path::Path, time::Duration};

    let Fixture {
        mut owner,
        tenant,
        user,
        miniapp,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let app_id = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ";
    owner.batch_execute(&format!(
        "UPDATE mp_miniapp.miniapp SET app_id = '{app_id}', approved_scopes = ARRAY['im.session','profile']
         WHERE id = '{miniapp}';
         UPDATE mp_auth.mp_user SET user_ref = 'mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ' WHERE id = '{user}';
         INSERT INTO mp_auth.scope_catalog (scope,title_i18n,description_i18n,consent_required,tenant_disableable)
         VALUES ('profile','{{\"en\":\"Profile\"}}','{{\"en\":\"Read fixture profile\"}}',true,true)
         ON CONFLICT (scope) DO UPDATE SET consent_required = true, min_auth_tier = 'basic',
         title_i18n = EXCLUDED.title_i18n, description_i18n = EXCLUDED.description_i18n;"
    )).unwrap();
    register_developer_client(&mut owner, tenant, miniapp, app_id, "client_secret_post");
    let address = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let prefix = format!("mp:developer-web-approval:{}:", Uuid::new_v4());
    let cache =
        CacheClient::open(&address, CacheKeyspace::new("test", Some(&prefix)).unwrap()).unwrap();
    let runtime = web::Data::new(DeviceChallengeRuntime::new(
        pool.clone(),
        cache,
        None,
        Arc::new(SystemClock),
    ));
    let verifier = web::Data::new(verifier);
    let issuer = web::Data::new(JwksRuntime::new(pool, Arc::new(SystemClock), None));
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = HttpServer::new(move || {
        App::new()
            .app_data(runtime.clone())
            .app_data(verifier.clone())
            .app_data(issuer.clone())
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::OAuth]),
                    &surfaces::SurfaceChains::offline(),
                    surfaces::mount_all,
                );
            })
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let handle = server.handle();
    actix_web::rt::spawn(server);

    let browser = tokio::process::Command::new("node")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .args([
            "--test",
            "--test-name-pattern",
            "developer authorization uses live Auth",
            "sdk/platforms/web/browser/launch-contract.mjs",
        ])
        .env("MP_TEST_AUTHORIZE_ORIGIN", origin)
        .env("MP_TEST_AUTHORIZE_DEVICE", session.expose())
        .env("MP_TEST_AUTHORIZE_ISSUER", DEVELOPER_ISSUER)
        .env("MP_TEST_AUTHORIZE_CLIENT_SECRET", DEVELOPER_SECRET)
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(45), browser).await;
    handle.stop(false).await;
    let output = output
        .expect("browser timed out")
        .expect("installed Node starts Chrome");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let checked = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.authorization_code WHERE tenant_id = '{tenant}') = 1
         AND EXISTS (SELECT 1 FROM mp_auth.authorization_code WHERE tenant_id = '{tenant}'
                     AND client_id = '{app_id}' AND state = 'consumed' AND scopes = ARRAY['profile'])
         AND EXISTS (SELECT 1 FROM mp_auth.access_token WHERE tenant_id = '{tenant}'
                     AND client_id = '{app_id}' AND scopes = ARRAY['profile'] AND origin_code_id IS NOT NULL)
         AND EXISTS (SELECT 1 FROM mp_auth.consent WHERE tenant_id = '{tenant}' AND miniapp_id = '{miniapp}'
                     AND user_id = '{user}' AND 'profile' = ANY(scopes)) AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(checked.ok);
}

/// Registers a confidential client and issuer visible to the restricted Auth connection.
fn register_developer_client(
    owner: &mut PgConnection,
    tenant: Uuid,
    miniapp: Uuid,
    developer: &str,
    method: &str,
) {
    use argon2::{password_hash::SaltString, Argon2, PasswordHasher};

    let hash = Argon2::default()
        .hash_password(
            DEVELOPER_SECRET.as_bytes(),
            &SaltString::encode_b64(&[23; 16]).unwrap(),
        )
        .unwrap()
        .to_string();
    owner.batch_execute(&format!(
        "INSERT INTO mp_saas.tenant_domain (tenant_id, domain, kind, state, verify_token)
           VALUES ('{tenant}', '{DEVELOPER_ISSUER}', 'auth_issuer', 'active', 'local-issuer-fixture');
         INSERT INTO mp_auth.oauth_client
             (tenant_id,miniapp_id,environment,client_id,secret_hash,redirect_uris,token_endpoint_auth_method)
           VALUES ('{tenant}','{miniapp}','production','{developer}','{hash}',ARRAY['{DEVELOPER_REDIRECT}'],'{method}');"
    )).unwrap();
}

/// Redeems a developer's bound code through the confidential client route using its registered issuer.
#[actix_web::test]
async fn should_redeem_registered_developer_code_with_basic_and_pkce() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use mp_server::surfaces::oauth_jwks::JwksRuntime;

    let Fixture {
        mut owner,
        tenant,
        user,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    let issuer = DEVELOPER_ISSUER;
    let redirect = DEVELOPER_REDIRECT;
    enable_offline_access(&mut owner, tenant, miniapp);
    register_developer_client(
        &mut owner,
        tenant,
        miniapp,
        developer,
        "client_secret_basic",
    );
    let runtime = JwksRuntime::new(pool, Arc::new(SystemClock), None);
    #[cfg(feature = "redis-cache")]
    let (app, mut redis) = {
        let (invalidator, redis) = grant_cache().await;
        (oauth_app!(verifier, runtime, invalidator), redis)
    };
    #[cfg(not(feature = "redis-cache"))]
    let app = oauth_app!(verifier, runtime);
    let (status, response) = authorize!(
        &app,
        session,
        json!({"client_id": developer, "scope": "im.session offline_access",
        "code_challenge": CHALLENGE, "code_challenge_method": "S256", "redirect_uri": redirect})
    );
    assert_eq!(status, 200, "{response}");
    let code = response["data"]["code"].as_str().unwrap();
    let auth = format!(
        "Basic {}",
        STANDARD.encode(format!("{developer}:{DEVELOPER_SECRET}"))
    );
    let exchange = |host: &str, authorization: Option<&str>, callback: &str| {
        let mut request = test::TestRequest::post()
            .uri("/oauth2/token")
            .insert_header(("host", host));
        if let Some(authorization) = authorization {
            request = request.insert_header(("authorization", authorization));
        }
        request
            .set_form([
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", VERIFIER),
                ("redirect_uri", callback),
            ])
            .to_request()
    };

    let missing = test::call_service(&app, exchange(issuer, None, redirect)).await;
    assert_eq!(missing.status(), 401);
    assert_eq!(missing.headers().get("www-authenticate").unwrap(), "Basic");
    let missing: Value = test::read_body_json(missing).await;
    assert_eq!(missing["code"], 3418, "{missing}");
    let wrong_auth = format!(
        "Basic {}",
        STANDARD.encode(format!("{developer}:wrong-local-secret"))
    );
    for (host, authorization, callback, expected) in [
        (
            "unknown-issuer.fixture.invalid",
            auth.as_str(),
            redirect,
            3410,
        ),
        (issuer, wrong_auth.as_str(), redirect, 3410),
        (
            issuer,
            auth.as_str(),
            "https://local-client.fixture.invalid/other",
            3417,
        ),
    ] {
        let rejected =
            test::call_service(&app, exchange(host, Some(authorization), callback)).await;
        let body: Value = test::read_body_json(rejected).await;
        assert_eq!(body["code"], expected, "{body}");
    }
    let exchanged = test::call_service(&app, exchange(issuer, Some(auth.as_str()), redirect)).await;
    let status = exchanged.status();
    let headers = exchanged.headers().clone();
    let body: Value = test::read_body_json(exchanged).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
    assert_eq!(body["expires_in"], 900);
    assert_eq!(body["scope"], "im.session offline_access");
    #[cfg(feature = "redis-cache")]
    let address = seed_access_hint(&mut redis, &body).await;
    let refresh_hash = hex::encode(
        OpaqueToken::presented_hash(
            TokenPrefix::RefreshToken,
            body["refresh_token"].as_str().unwrap(),
        )
        .unwrap(),
    );
    let access_hash = hex::encode(
        OpaqueToken::presented_hash(
            TokenPrefix::AccessToken,
            body["access_token"].as_str().unwrap(),
        )
        .unwrap(),
    );
    let replay = test::call_service(&app, exchange(issuer, Some(auth.as_str()), redirect)).await;
    let replay: Value = test::read_body_json(replay).await;
    assert_eq!(replay["code"], 3411, "{replay}");
    assert_eq!(replay["details"]["reason"], "code_reused");
    #[cfg(feature = "redis-cache")]
    assert!(
        !has_access_hint(&mut redis, &address).await,
        "developer code replay must evict the revoked access hint before returning"
    );
    assert!(diesel::sql_query(format!(
        "SELECT EXISTS (SELECT 1 FROM mp_auth.access_token a
                         JOIN mp_auth.authorization_code c ON c.id = a.origin_code_id AND c.tenant_id = a.tenant_id
                         WHERE a.tenant_id = '{tenant}' AND a.user_id = '{user}' AND a.client_id = '{developer}'
                           AND a.token_hash = decode('{access_hash}','hex') AND a.revoked_at IS NOT NULL
                           AND c.state = 'consumed' AND c.redirect_uri = '{redirect}'
                           AND EXISTS (SELECT 1 FROM mp_auth.refresh_family f JOIN mp_auth.refresh_token r ON r.family_id = f.id
                                       WHERE f.id = a.refresh_family_id AND f.origin_code_id = c.id
                                         AND f.state = 'revoked' AND f.sdk_scopes IS NULL
                                         AND r.token_hash = decode('{refresh_hash}', 'hex')))
           AND EXISTS (SELECT 1 FROM mp_auth.consent WHERE user_id = '{user}' AND miniapp_id = '{miniapp}'
                        AND last_used_at IS NOT NULL) AS ok"
    )).get_result::<Check>(&mut owner).unwrap().ok);
}

/// Verifies code and refresh identity tokens against the issuer's published RSA key.
#[actix_web::test]
async fn should_sign_developer_openid_tokens_bound_to_the_issuer_and_access_token() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
    use mp_server::{
        security::kms::LocalKmsEnvelope,
        services::tenant_key::TenantKeyService,
        surfaces::{oauth_jwks::JwksRuntime, IdTokenRuntime},
    };
    use sha2::{Digest, Sha256};

    #[derive(QueryableByName)]
    struct LoginTime {
        #[diesel(sql_type = diesel::sql_types::Timestamptz)]
        auth_time: chrono::DateTime<chrono::Utc>,
    }
    let Fixture {
        mut owner,
        tenant,
        user,
        device,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    enable_offline_access(&mut owner, tenant, miniapp);
    register_developer_client(&mut owner, tenant, miniapp, developer, "client_secret_post");
    let key_dir = tempfile::tempdir().unwrap();
    let rsa_path = key_dir.path().join("rsa.pem");
    let generated = std::process::Command::new("openssl")
        .args([
            "genpkey",
            "-algorithm",
            "RSA",
            "-pkeyopt",
            "rsa_keygen_bits:2048",
            "-out",
        ])
        .arg(&rsa_path)
        .output()
        .unwrap();
    assert!(generated.status.success());
    let public = std::process::Command::new("openssl")
        .args(["rsa", "-noout", "-modulus", "-in"])
        .arg(&rsa_path)
        .output()
        .unwrap();
    assert!(public.status.success());
    let modulus_hex = std::str::from_utf8(&public.stdout)
        .unwrap()
        .trim()
        .strip_prefix("Modulus=")
        .unwrap();
    let modulus = URL_SAFE_NO_PAD.encode(hex::decode(modulus_hex).unwrap());
    let exponent = "AQAB";
    let key_ref = "local:developer-oidc-fixture";
    let kid = "developer-oidc-rsa-fixture";
    owner.batch_execute(&format!(
        "UPDATE public.tenants SET tenant_ref = 'mp_tnt_oidc_fixture' WHERE id = '{tenant}';
         UPDATE mp_miniapp.miniapp SET approved_scopes = ARRAY['openid','profile','unionid','offline_access'] WHERE id = '{miniapp}';
         UPDATE mp_auth.consent SET scopes = ARRAY['profile','unionid','offline_access'] WHERE user_id = '{user}' AND miniapp_id = '{miniapp}';
         UPDATE mp_auth.mp_user SET nickname = 'OIDC Fixture', locale = 'zh-CN',
             avatar_url = 'https://local-client.fixture.invalid/avatar', email = 'private@example.invalid',
             phone_e164 = '+15550100000' WHERE id = '{user}';
         INSERT INTO mp_auth.scope_catalog (scope,title_i18n,description_i18n,consent_required,tenant_disableable)
           VALUES ('openid','{{}}','{{}}',false,true),('profile','{{}}','{{}}',false,true),('unionid','{{}}','{{}}',false,true)
           ON CONFLICT (scope) DO NOTHING;
         INSERT INTO mp_auth.signing_key (kid,tenant_id,alg,public_jwk,kms_ref,state)
           VALUES ('{kid}','{tenant}','RS256',jsonb_build_object('n','{modulus}','e','{exponent}'),'{key_ref}','current');"
    )).unwrap();
    let auth_time = diesel::sql_query(format!(
        "SELECT created_at AS auth_time FROM mp_auth.device_session WHERE tenant_id = '{tenant}' AND device_key_id = '{device}'"
    )).get_result::<LoginTime>(&mut owner).unwrap().auth_time.timestamp();
    let signer =
        IdTokenRuntime::local("development", key_ref, &std::fs::read(&rsa_path).unwrap()).unwrap();
    let wrapping_path = key_dir.path().join("wrap.bin");
    std::fs::write(&wrapping_path, [0x67; 32]).unwrap();
    let envelope = Arc::new(LocalKmsEnvelope::from_file("development", &wrapping_path).unwrap());
    let tenant_keys = TenantKeyService::new(pool.clone(), envelope, "local:developer-oidc-wrap");
    let app = oauth_app!(
        verifier,
        JwksRuntime::new(pool, Arc::new(SystemClock), None),
        tenant_keys,
        signer
    );
    let (status, authorized) = authorize!(
        &app,
        session,
        json!({"client_id":developer,
        "scope":"openid profile unionid offline_access", "nonce":"fixture-id-token-nonce",
        "code_challenge":CHALLENGE, "code_challenge_method":"S256"})
    );
    assert_eq!(status, 200, "{authorized}");
    let code = authorized["data"]["code"].as_str().unwrap();
    let exchange = |grant: &str, proof: &[(&str, &str)]| {
        let mut fields = vec![
            ("grant_type", grant),
            ("client_id", developer),
            ("client_secret", DEVELOPER_SECRET),
        ];
        fields.extend_from_slice(proof);
        test::TestRequest::post()
            .uri("/oauth2/token")
            .insert_header(("host", DEVELOPER_ISSUER))
            .set_form(fields)
            .to_request()
    };
    let redeem = || {
        exchange(
            "authorization_code",
            &[("code", code), ("code_verifier", VERIFIER)],
        )
    };
    owner.batch_execute(&format!(
        "UPDATE mp_auth.signing_key SET public_jwk = jsonb_build_object('n','AQAB','e','{exponent}') WHERE kid = '{kid}'"
    )).unwrap();
    let unavailable = test::call_service(&app, redeem()).await;
    assert_eq!(unavailable.status(), 503);
    let unspent = diesel::sql_query(format!(
        "SELECT EXISTS (SELECT 1 FROM mp_auth.authorization_code WHERE tenant_id = '{tenant}' AND state = 'issued')
            AND NOT EXISTS (SELECT 1 FROM mp_auth.access_token WHERE tenant_id = '{tenant}') AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(unspent.ok);
    owner.batch_execute(&format!(
        "UPDATE mp_auth.signing_key SET public_jwk = jsonb_build_object('n','{modulus}','e','{exponent}') WHERE kid = '{kid}'"
    )).unwrap();
    let first = test::call_service(&app, redeem()).await;
    let status = first.status();
    let first: Value = test::read_body_json(first).await;
    assert_eq!(status, 200, "{first}");
    let refreshed = test::call_service(
        &app,
        exchange(
            "refresh_token",
            &[("refresh_token", first["refresh_token"].as_str().unwrap())],
        ),
    )
    .await;
    let status = refreshed.status();
    let refreshed: Value = test::read_body_json(refreshed).await;
    assert_eq!(status, 200, "{refreshed}");
    let discovery = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/.well-known/jwks.json")
            .insert_header(("host", DEVELOPER_ISSUER))
            .to_request(),
    )
    .await;
    assert_eq!(discovery.status(), 200);
    let published: Value = test::read_body_json(discovery).await;
    let jwk = published["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|key| key["kid"] == kid)
        .unwrap();
    let public_key =
        DecodingKey::from_rsa_components(jwk["n"].as_str().unwrap(), jwk["e"].as_str().unwrap())
            .unwrap();
    let mut validation = Validation::new(Algorithm::RS256);
    let issuer = format!("https://{DEVELOPER_ISSUER}");
    validation.set_issuer(&[&issuer]);
    validation.set_audience(&[developer]);
    let inspect = |response: &Value| {
        let token = decode::<Value>(
            response["id_token"].as_str().unwrap(),
            &public_key,
            &validation,
        )
        .unwrap();
        assert_eq!(token.header.kid.as_deref(), Some(kid));
        let claims = token.claims;
        let access_hash = Sha256::digest(response["access_token"].as_str().unwrap().as_bytes());
        assert_eq!(
            claims["at_hash"],
            URL_SAFE_NO_PAD.encode(&access_hash[..16])
        );
        assert_eq!(claims["auth_time"], auth_time);
        assert_eq!(
            claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(),
            900
        );
        assert_eq!(claims["tenant"], "mp_tnt_oidc_fixture");
        assert_eq!(claims["azp"], developer);
        assert_eq!(claims["name"], "OIDC Fixture");
        assert_eq!(
            claims["picture"],
            "https://local-client.fixture.invalid/avatar"
        );
        assert_eq!(claims["locale"], "zh-CN");
        assert!(claims.get("email").is_none() && claims.get("phone_number").is_none());
        claims
    };
    let initial_claims = inspect(&first);
    let refresh_claims = inspect(&refreshed);
    assert_eq!(initial_claims["nonce"], "fixture-id-token-nonce");
    assert!(refresh_claims.get("nonce").is_none());
    assert_eq!(initial_claims["sub"], refresh_claims["sub"]);
    assert_eq!(initial_claims["unionid"], refresh_claims["unionid"]);
    let subject = initial_claims["sub"].as_str().unwrap();
    let union = initial_claims["unionid"].as_str().unwrap();
    let persisted = diesel::sql_query(format!(
        "SELECT EXISTS (SELECT 1 FROM mp_auth.openid_mapping WHERE user_id = '{user}' AND miniapp_id = '{miniapp}' AND openid = '{subject}')
           AND EXISTS (SELECT 1 FROM mp_auth.unionid_mapping WHERE user_id = '{user}' AND unionid = '{union}') AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(persisted.ok);
}

/// A registered POST credential can redeem fresh codes while a bad PKCE proof burns only its code.
#[actix_web::test]
async fn should_consume_failed_pkce_only_after_authenticating_the_post_client() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use mp_server::surfaces::oauth_jwks::JwksRuntime;

    let Fixture {
        mut owner,
        tenant,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    register_developer_client(&mut owner, tenant, miniapp, developer, "client_secret_post");
    let runtime = JwksRuntime::new(pool, Arc::new(SystemClock), None);
    let app = oauth_app!(verifier, runtime);
    let authorization = json!({"client_id": developer, "scope": "im.session", "code_challenge": CHALLENGE,
                              "code_challenge_method": "S256", "redirect_uri": DEVELOPER_REDIRECT});
    let (status, response) = authorize!(&app, session, authorization);
    assert_eq!(status, 200, "{response}");
    let code = response["data"]["code"].as_str().unwrap();
    let basic = format!(
        "Basic {}",
        STANDARD.encode(format!("{developer}:{DEVELOPER_SECRET}"))
    );
    let wrong_method = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/oauth2/token")
            .insert_header(("host", DEVELOPER_ISSUER))
            .insert_header(("authorization", basic))
            .set_form([
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", "invalid"),
                ("redirect_uri", DEVELOPER_REDIRECT),
            ])
            .to_request(),
    )
    .await;
    let body: Value = test::read_body_json(wrong_method).await;
    assert_eq!(body["code"], 3410, "{body}");

    let exchange = |code: &str, proof: &str| {
        test::TestRequest::post()
            .uri("/oauth2/token")
            .insert_header(("host", DEVELOPER_ISSUER))
            .set_form([
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", proof),
                ("redirect_uri", DEVELOPER_REDIRECT),
                ("client_id", developer),
                ("client_secret", DEVELOPER_SECRET),
            ])
            .to_request()
    };
    for (proof, reason) in [("invalid", "pkce_mismatch"), (VERIFIER, "code_reused")] {
        let rejected = test::call_service(&app, exchange(code, proof)).await;
        let body: Value = test::read_body_json(rejected).await;
        assert_eq!(body["code"], 3411, "{body}");
        assert_eq!(body["details"]["reason"], reason);
    }
    let (status, response) = authorize!(&app, session, authorization);
    assert_eq!(status, 200, "{response}");
    let fresh = response["data"]["code"].as_str().unwrap();
    let exchanged = test::call_service(&app, exchange(fresh, VERIFIER)).await;
    assert_eq!(exchanged.status(), 200);
    let body: Value = test::read_body_json(exchanged).await;
    assert!(body.get("refresh_token").is_none());
}

/// Maintains narrowing across developer refresh generations and retires the original family on reuse.
#[actix_web::test]
async fn should_rotate_developer_refresh_scope_and_revoke_the_family_on_reuse() {
    use mp_server::surfaces::oauth_jwks::JwksRuntime;

    let Fixture {
        mut owner,
        tenant,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    enable_offline_access(&mut owner, tenant, miniapp);
    register_developer_client(&mut owner, tenant, miniapp, developer, "client_secret_post");
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.oauth_client SET webhook_url = 'https://fixture.invalid/revocations',
           webhook_events = ARRAY['authorization.revoked'] WHERE client_id = '{developer}'"
        ))
        .unwrap();
    let runtime = JwksRuntime::new(pool, Arc::new(SystemClock), None);
    #[cfg(feature = "redis-cache")]
    let (app, mut redis) = {
        let (invalidator, redis) = grant_cache().await;
        (oauth_app!(verifier, runtime, invalidator), redis)
    };
    #[cfg(not(feature = "redis-cache"))]
    let app = oauth_app!(verifier, runtime);
    let (status, authorization) = authorize!(
        &app,
        session,
        json!({"client_id": developer,
        "scope": "im.session offline_access", "code_challenge": CHALLENGE, "code_challenge_method": "S256"})
    );
    assert_eq!(status, 200, "{authorization}");
    let code = authorization["data"]["code"].as_str().unwrap();
    let issued = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/oauth2/token")
            .insert_header(("host", DEVELOPER_ISSUER))
            .set_form([
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", VERIFIER),
                ("client_id", developer),
                ("client_secret", DEVELOPER_SECRET),
            ])
            .to_request(),
    )
    .await;
    let body: Value = test::read_body_json(issued).await;
    let initial = body["refresh_token"]
        .as_str()
        .expect("initial developer refresh token");
    // An older Auth replica can still write a generation-zero family during a rolling upgrade.
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.refresh_family SET developer_scopes = NULL
         WHERE tenant_id = '{tenant}' AND client_id = '{developer}' AND generation = 0"
        ))
        .unwrap();
    let rotate = |refresh: &str, scope: Option<&str>| {
        let mut fields = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", developer),
            ("client_secret", DEVELOPER_SECRET),
        ];
        fields.extend(scope.map(|value| ("scope", value)));
        test::TestRequest::post()
            .uri("/oauth2/token")
            .insert_header(("host", DEVELOPER_ISSUER))
            .set_form(fields)
            .to_request()
    };

    let isolated =
        test::call_service(&app, refresh_request(&session, &client_id, initial, None)).await;
    let isolated: Value = test::read_body_json(isolated).await;
    assert_eq!(isolated["code"], 3411, "{isolated}");
    let rotated = test::call_service(&app, rotate(initial, Some("im.session"))).await;
    let status = rotated.status();
    let first: Value = test::read_body_json(rotated).await;
    assert_eq!(status, 200, "{first}");
    assert_eq!(first["scope"], "im.session");
    let current = first["refresh_token"].as_str().unwrap();
    assert_ne!(current, initial);

    let expanded =
        test::call_service(&app, rotate(current, Some("im.session offline_access"))).await;
    let expanded: Value = test::read_body_json(expanded).await;
    assert_eq!(expanded["code"], 3412, "{expanded}");
    owner.batch_execute(&format!(
        "UPDATE mp_auth.consent SET revoked_at = now() WHERE tenant_id = '{tenant}' AND miniapp_id = '{miniapp}'"
    )).unwrap();
    let stale = test::call_service(&app, rotate(current, None)).await;
    let stale: Value = test::read_body_json(stale).await;
    assert_eq!(stale["code"], 3414, "{stale}");
    owner.batch_execute(&format!(
        "UPDATE mp_auth.consent SET revoked_at = NULL WHERE tenant_id = '{tenant}' AND miniapp_id = '{miniapp}'"
    )).unwrap();
    let rotated = test::call_service(&app, rotate(current, None)).await;
    let status = rotated.status();
    let second: Value = test::read_body_json(rotated).await;
    assert_eq!(status, 200, "{second}");
    assert_eq!(second["scope"], "im.session");
    let newest = second["refresh_token"].as_str().unwrap();

    #[cfg(feature = "redis-cache")]
    let addresses =
        {
            let mut addresses = Vec::new();
            for grant in [&body, &first, &second] {
                addresses.push(seed_access_hint(&mut redis, grant).await);
            }
            owner.batch_execute(
            "ALTER TABLE mp_notify.webhook_delivery ADD CONSTRAINT reject_refresh_reuse_fixture
             CHECK (event <> 'authorization.revoked') NOT VALID"
        ).unwrap();
            let rejected = test::call_service(&app, rotate(initial, None)).await;
            assert_eq!(rejected.status().as_u16(), 503);
            owner.batch_execute(
            "ALTER TABLE mp_notify.webhook_delivery DROP CONSTRAINT reject_refresh_reuse_fixture"
        ).unwrap();
            for address in &addresses {
                assert!(
                    has_access_hint(&mut redis, address).await,
                    "rolling back refresh reuse must retain each existing cache key"
                );
            }
            addresses
        };
    let reused = test::call_service(&app, rotate(initial, None)).await;
    let reused: Value = test::read_body_json(reused).await;
    assert_eq!(reused["code"], 3415, "{reused}");
    #[cfg(feature = "redis-cache")]
    for address in &addresses {
        assert!(
            !has_access_hint(&mut redis, address).await,
            "developer refresh reuse must evict every cached access token in the family"
        );
    }
    let revoked = test::call_service(&app, rotate(newest, None)).await;
    let revoked: Value = test::read_body_json(revoked).await;
    assert_eq!(revoked["code"], 3414, "{revoked}");
    assert_refresh_alert_samples!(&app, "3");
    let state = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.refresh_family WHERE tenant_id = '{tenant}'
                AND client_id = '{developer}' AND state = 'revoked' AND generation = 2 AND revoked_reason = 'reuse'
                AND developer_scopes = ARRAY['im.session']) = 1
            AND (SELECT count(*) FROM mp_auth.access_token WHERE tenant_id = '{tenant}' AND client_id = '{developer}'
                 AND revoked_at IS NOT NULL AND refresh_family_id IS NOT NULL) = 3
            AND (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id = '{tenant}' AND client_id = '{developer}'
                 AND event = 'authorization.revoked' AND payload ->> 'reason' = 'refresh_reuse') = 1
            AND (SELECT count(*) FROM mp_analytics.analytics_outbox WHERE tenant_id = '{tenant}'
                 AND event = 'TokenIssued' AND payload ->> 'grant' = 'refresh_token') = 2 AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(state.ok);
}

/// Backfills existing initial grants and preserves narrowing when the migration is reverted and reapplied.
#[actix_web::test]
async fn should_migrate_developer_refresh_scopes_without_restoring_rotated_privileges() {
    const UP: &str = include_str!(
        "../../../db/migrations/core/2026-12-02-000058_0058_developer_refresh_scope/up.sql"
    );
    const DOWN: &str = include_str!(
        "../../../db/migrations/core/2026-12-02-000058_0058_developer_refresh_scope/down.sql"
    );
    let Fixture {
        mut owner,
        tenant,
        user,
        device,
        miniapp,
        client_id,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    let legacy = Uuid::now_v7();
    let unrotated = Uuid::now_v7();
    let sdk = Uuid::now_v7();
    enable_offline_access(&mut owner, tenant, miniapp);
    register_developer_client(&mut owner, tenant, miniapp, developer, "client_secret_post");
    owner.batch_execute(DOWN).unwrap();
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.scope_catalog
            (scope,title_i18n,description_i18n,consent_required,tenant_disableable,reconfirm_each_time)
          VALUES ('fixture.once','{{}}','{{}}',true,true,true);
         INSERT INTO mp_auth.authorization_code
            (id,tenant_id,user_id,client_id,device_key_id,code_hash,code_challenge,scopes,state,expires_at)
         SELECT coordinate, '{tenant}', '{user}', client_id, '{device}', decode(repeat(bytes,32),'hex'),
                '{CHALLENGE}', ARRAY['fixture.once','offline_access','im.session'], 'consumed', now() + interval '60 seconds'
         FROM (VALUES ('{legacy}'::uuid,'{developer}','a1'),('{unrotated}'::uuid,'{developer}','a2'),
                      ('{sdk}'::uuid,'{client_id}','a3')) seed(coordinate,client_id,bytes);
         INSERT INTO mp_auth.refresh_family (id,tenant_id,user_id,client_id,device_key_id,origin_code_id,
                                            absolute_expires_at,sdk_scopes)
         SELECT id,tenant_id,user_id,client_id,device_key_id,id,now() + interval '90 days',
                CASE WHEN client_id = '{client_id}' THEN ARRAY['im.session','offline_access'] END
           FROM mp_auth.authorization_code WHERE id IN ('{legacy}','{unrotated}','{sdk}');"
    )).unwrap();
    owner.batch_execute(UP).unwrap();
    let backfill = diesel::sql_query(format!(
        "SELECT (SELECT count(*) FROM mp_auth.refresh_family WHERE id IN ('{legacy}','{unrotated}')
                 AND developer_scopes = ARRAY['im.session','offline_access'] AND sdk_scopes IS NULL) = 2
             AND EXISTS (SELECT 1 FROM mp_auth.refresh_family WHERE id = '{sdk}' AND developer_scopes IS NULL
                         AND sdk_scopes = ARRAY['im.session','offline_access']) AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(backfill.ok);
    owner.batch_execute(&format!(
        "UPDATE mp_auth.refresh_family SET generation = 1, developer_scopes = ARRAY['im.session'] WHERE id = '{legacy}';
         INSERT INTO mp_auth.access_token
           (token_hash,tenant_id,kind,user_id,client_id,scopes,refresh_family_id,generation,origin_code_id,expires_at)
         VALUES (decode(repeat('b1',32),'hex'),'{tenant}','user','{user}','{developer}',ARRAY['im.session'],
                 '{legacy}',1,'{legacy}',now() + interval '15 minutes');"
    )).unwrap();
    owner.batch_execute(DOWN).unwrap();
    owner.batch_execute(UP).unwrap();
    let reapplied = diesel::sql_query(format!(
        "SELECT EXISTS (SELECT 1 FROM mp_auth.refresh_family WHERE id = '{legacy}' AND state = 'revoked'
                         AND revoked_reason = 'developer_scope_rollback' AND developer_scopes IS NULL)
             AND EXISTS (SELECT 1 FROM mp_auth.access_token WHERE refresh_family_id = '{legacy}' AND revoked_at IS NOT NULL)
             AND EXISTS (SELECT 1 FROM mp_auth.refresh_family WHERE id = '{unrotated}' AND state = 'active'
                         AND developer_scopes = ARRAY['im.session','offline_access'])
             AND EXISTS (SELECT 1 FROM mp_auth.refresh_family WHERE id = '{sdk}' AND state = 'active'
                         AND sdk_scopes = ARRAY['im.session','offline_access'] AND developer_scopes IS NULL) AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(reapplied.ok);
}

/// Checks developer authorization without allowing it to use the derived SDK client.
#[actix_web::test]
async fn should_apply_developer_client_redirect_scope_and_environment() {
    let Fixture {
        mut owner,
        tenant,
        device,
        miniapp,
        client_id,
        session,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    let sandbox = format!("{developer}.sandbox");
    let redirect = "https://fixture.example/callback";
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id,redirect_uris)
           VALUES ('{tenant}','{miniapp}','production','{developer}',ARRAY['{redirect}']),
                  ('{tenant}','{miniapp}','sandbox','{sandbox}',ARRAY['{redirect}']);
         INSERT INTO mp_auth.scope_catalog (scope,title_i18n,description_i18n,consent_required,tenant_disableable)
           VALUES ('fixture.consent','{{}}','{{}}',true,true);
         UPDATE mp_miniapp.miniapp SET approved_scopes = ARRAY['im.session','fixture.consent']
           WHERE id = '{miniapp}';"
    )).unwrap();
    let app = oauth_app!(verifier);
    let mut request = json!({
        "client_id": developer, "scope": "im.session",
        "redirect_uri": redirect, "prompt": "none",
        "code_challenge": CHALLENGE, "code_challenge_method": "S256",
    });
    let (status, granted) = authorize!(&app, session, request);
    assert_eq!(status, 200);
    assert_eq!(granted["data"]["status"], "code");
    assert_eq!(granted["data"]["expires_in"], 60);
    let code = granted["data"]["code"].as_str().unwrap();
    let digest = OpaqueToken::presented_hash(TokenPrefix::AuthorizationCode, code).unwrap();
    assert!(
        diesel::sql_query(format!(
            "SELECT client_id = '{developer}' AND redirect_uri = '{redirect}'
            AND code_challenge = '{CHALLENGE}' AS ok
         FROM mp_auth.authorization_code WHERE code_hash = decode('{}','hex')",
            hex::encode(digest),
        ))
        .get_result::<Check>(&mut owner)
        .unwrap()
        .ok
    );

    request["redirect_uri"] = json!(format!("{redirect}/extra"));
    let (_, denial) = authorize!(&app, session, request);
    assert_eq!(denial["code"], 3417);
    request["redirect_uri"] = json!(redirect);
    request["scope"] = json!("not.approved");
    let (_, denial) = authorize!(&app, session, request);
    assert_eq!(denial["code"], 3412);
    assert_eq!(denial["details"]["scopes"], json!(["not.approved"]));
    request["scope"] = json!("fixture.consent");
    let (_, denial) = authorize!(&app, session, request);
    assert_eq!(denial["code"], 3413);

    request["scope"] = json!("im.session");
    request["client_id"] = json!(sandbox);
    let (_, denial) = authorize!(&app, session, request);
    assert_eq!(denial["code"], 3410);
    owner.batch_execute(&format!(
        "UPDATE mp_auth.device_session SET host_key_environment = 'sandbox' WHERE device_key_id = '{device}';"
    )).unwrap();
    let (_, granted) = authorize!(&app, session, request);
    assert_eq!(granted["data"]["status"], "code");
    assert!(
        diesel::sql_query(format!(
            "SELECT count(*) = 2 AND count(*) FILTER (WHERE client_id = '{sandbox}') = 1 AS ok
           FROM mp_auth.authorization_code WHERE tenant_id = '{tenant}'"
        ))
        .get_result::<Check>(&mut owner)
        .unwrap()
        .ok
    );
}

/// Binds a pending reference to its device and consumes a denial exactly once.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_reserve_bound_developer_consent_in_redis() {
    use mp_infra::{
        cache::{CacheClient, CacheKeyspace},
        redis_state::RedisStateClient,
    };
    use mp_server::surfaces::device_challenge::DeviceChallengeRuntime;

    let Fixture {
        mut owner,
        tenant,
        host,
        user,
        device,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    let other_session = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let other_digest = hex::encode(other_session.hash());
    let other_device = Uuid::now_v7();
    owner
        .batch_execute(&format!(
            "INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id)
           VALUES ('{tenant}','{miniapp}','production','{developer}');
         DELETE FROM mp_auth.consent WHERE user_id = '{user}' AND miniapp_id = '{miniapp}';
         INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key, user_id)
           VALUES ('{other_device}', '{tenant}', '{host}', decode(repeat('03',32),'hex'),
                   decode(repeat('04',32),'hex'), '{user}');
         INSERT INTO mp_auth.device_session (token_hash, tenant_id, device_key_id, user_id, expires_at)
           VALUES (decode('{other_digest}', 'hex'), '{tenant}', '{other_device}', '{user}', now() + interval '1 hour');"
        ))
        .unwrap();
    let address = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let prefix = format!("mp:developer-consent:{}:", Uuid::new_v4());
    let cache =
        CacheClient::open(&address, CacheKeyspace::new("test", Some(&prefix)).unwrap()).unwrap();
    let runtime = DeviceChallengeRuntime::new(pool, cache.clone(), None, Arc::new(SystemClock));
    let app = oauth_app!(verifier, runtime);
    let (status, response) = authorize!(
        &app,
        session,
        json!({
            "client_id": developer, "scope": "im.session",
            "code_challenge": CHALLENGE, "code_challenge_method": "S256",
        })
    );
    assert_eq!(status, 200);
    let data = &response["data"];
    assert_eq!(data["status"], "consent_required");
    assert_eq!(data["consent"]["app"]["name"], "SDK OAuth app");
    assert_eq!(data["consent"]["scopes"][0]["scope"], "im.session");
    assert!(data.get("code").is_none());
    let reference = data["consent_ref"].as_str().unwrap();
    assert_eq!(reference.len(), 22);
    let payload: Vec<u8> = cache
        .connect()
        .await
        .unwrap()
        .get(&format!("mp:consent:{reference}"))
        .await
        .unwrap();
    let pending: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(pending["tenant_id"], tenant.to_string());
    assert_eq!(pending["user_id"], user.to_string());
    assert_eq!(pending["device_key_id"], device.to_string());
    assert_eq!(pending["client_id"], developer);
    assert_eq!(pending["requested"], json!(["im.session"]));
    assert_eq!(pending["need"], json!(["im.session"]));
    assert_eq!(pending["code_challenge"], CHALLENGE);
    let ttl = RedisStateClient::open(&address)
        .unwrap()
        .connect()
        .unwrap()
        .ttl(&format!("{prefix}consent:{reference}"))
        .unwrap();
    assert!((590..=600).contains(&ttl));

    let mismatch = decide_consent!(&app, other_session, reference, "deny", json!([]));
    let body: Value = test::read_body_json(mismatch).await;
    assert_eq!(body["code"], 3411, "{body}");
    assert_eq!(body["details"]["reason"], "consent_expired", "{body}");

    let denied = decide_consent!(&app, session, reference, "deny", json!([]));
    assert_eq!(denied.status(), 200, "device can deny pending consent");
    assert_eq!(denied.headers().get("cache-control").unwrap(), "no-store");
    let body: Value = test::read_body_json(denied).await;
    assert_eq!(body["data"], json!({"status": "denied"}));

    let replay = decide_consent!(&app, session, reference, "deny", json!([]));
    let body: Value = test::read_body_json(replay).await;
    assert_eq!(body["code"], 3411, "{body}");
    assert_eq!(body["details"]["reason"], "consent_expired", "{body}");
    assert!(
        diesel::sql_query(format!(
        "SELECT NOT EXISTS (SELECT 1 FROM mp_auth.authorization_code WHERE tenant_id = '{tenant}')
             AND NOT EXISTS (SELECT 1 FROM mp_auth.consent WHERE user_id = '{user}' AND miniapp_id = '{miniapp}') AS ok"
    ))
        .get_result::<Check>(&mut owner)
        .unwrap()
        .ok
    );
}

/// Issues only the effective scopes and persists only scopes that can be reused.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_issue_developer_code_with_partial_consent() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::surfaces::device_challenge::DeviceChallengeRuntime;

    let Fixture {
        mut owner,
        tenant,
        user,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id,redirect_uris)
             VALUES ('{tenant}','{miniapp}','production','{developer}',ARRAY['https://app.example.test/return']);
         INSERT INTO mp_auth.scope_catalog (scope,title_i18n,description_i18n,consent_required,tenant_disableable,reconfirm_each_time)
             VALUES ('fixture.keep','{{}}','{{}}',true,true,false),
                    ('fixture.once','{{}}','{{}}',true,true,true),
                    ('fixture.skip','{{}}','{{}}',true,true,false),
                    ('fixture.silent','{{}}','{{}}',false,true,false);
         UPDATE mp_miniapp.miniapp SET approved_scopes = ARRAY['im.session','fixture.keep','fixture.once','fixture.skip','fixture.silent']
             WHERE id = '{miniapp}';"
    )).unwrap();
    let address = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let prefix = format!("mp:developer-consent:{}:", Uuid::new_v4());
    let cache =
        CacheClient::open(&address, CacheKeyspace::new("test", Some(&prefix)).unwrap()).unwrap();
    let runtime = DeviceChallengeRuntime::new(pool, cache, None, Arc::new(SystemClock));
    let app = oauth_app!(verifier, runtime);

    let (status, response) = authorize!(
        &app,
        session,
        json!({"client_id": developer,
            "scope": "im.session fixture.keep fixture.once fixture.skip fixture.silent",
            "redirect_uri": "https://app.example.test/return", "nonce": "local-consent",
            "code_challenge": CHALLENGE, "code_challenge_method": "S256"})
    );
    assert_eq!(status, 200, "{response}");
    let reference = response["data"]["consent_ref"].as_str().unwrap();

    let invalid = decide_consent!(
        &app,
        session,
        reference,
        "approve",
        json!(["not-displayed"])
    );
    let body: Value = test::read_body_json(invalid).await;
    assert_eq!(body["code"], 3412, "{body}");
    let approved = decide_consent!(
        &app,
        session,
        reference,
        "approve",
        json!(["fixture.once", "fixture.keep"])
    );
    assert_eq!(
        approved.status(),
        200,
        "device can approve a subset of pending consent"
    );
    let body: Value = test::read_body_json(approved).await;
    let data = &body["data"];
    assert_eq!(data["status"], "code");
    assert_eq!(data["expires_in"], 60);
    assert_eq!(
        data["granted_scopes"],
        json!([
            "fixture.keep",
            "fixture.once",
            "fixture.silent",
            "im.session"
        ])
    );

    let code_hash = hex::encode(
        OpaqueToken::presented_hash(
            TokenPrefix::AuthorizationCode,
            data["code"].as_str().unwrap(),
        )
        .unwrap(),
    );
    let replay = decide_consent!(&app, session, reference, "approve", json!(["fixture.once"]));
    let replay: Value = test::read_body_json(replay).await;
    assert_eq!(replay["code"], 3411, "{replay}");
    assert!(diesel::sql_query(format!(
        "SELECT EXISTS (SELECT 1 FROM mp_auth.consent
           WHERE user_id = '{user}' AND miniapp_id = '{miniapp}' AND revoked_at IS NULL
             AND scopes = ARRAY['fixture.keep','im.session'])
         AND EXISTS (SELECT 1 FROM mp_auth.authorization_code WHERE code_hash = decode('{code_hash}','hex')
             AND client_id = '{developer}' AND code_challenge = '{CHALLENGE}' AND nonce = 'local-consent'
             AND redirect_uri = 'https://app.example.test/return' AND expires_at - created_at = interval '60 seconds'
             AND scopes = ARRAY['fixture.keep','fixture.once','fixture.silent','im.session'])
         AND (SELECT count(*) FROM mp_analytics.analytics_outbox
              WHERE tenant_id = '{tenant}' AND event = 'ConsentGranted'
                AND payload = jsonb_build_object('app_id', '{miniapp}'::uuid, 'scopes_count', 4)) = 1 AS ok"
    )).get_result::<Check>(&mut owner).unwrap().ok);
}

/// Opens the test cache and local KMS provider without reaching any network service outside the fixture.
#[cfg(feature = "redis-cache")]
fn developer_webhook_dependencies(
    pool: &mp_server::db::DbPool,
) -> (DeviceChallengeRuntime, Arc<LocalKmsEnvelope>) {
    use mp_infra::cache::{CacheClient, CacheKeyspace};

    let address = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let prefix = format!("mp:developer-webhook:{}:", Uuid::new_v4());
    let cache =
        CacheClient::open(&address, CacheKeyspace::new("test", Some(&prefix)).unwrap()).unwrap();
    let runtime = DeviceChallengeRuntime::new(pool.clone(), cache, None, Arc::new(SystemClock));
    let secret_dir = tempfile::tempdir().unwrap();
    let key_path = secret_dir.path().join("kms.bin");
    std::fs::write(&key_path, [0x54; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_path).unwrap());
    (runtime, kms)
}

/// Enqueues one first-authorization event for each subscribed client using the durable pairwise subject.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_enqueue_the_first_developer_authorization_with_pairwise_openid() {
    let Fixture {
        mut owner,
        tenant,
        user,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    owner.batch_execute(&format!(
        "DELETE FROM mp_auth.consent WHERE user_id = '{user}' AND miniapp_id = '{miniapp}';
         INSERT INTO mp_auth.oauth_client
             (tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events)
           VALUES ('{tenant}','{miniapp}','production','{developer}','https://fixture.invalid/notify',ARRAY['user.authorized']),
                  ('{tenant}','{miniapp}','sandbox','{developer}.sandbox','https://fixture.invalid/sandbox',ARRAY['user.authorized']);
         INSERT INTO mp_auth.scope_catalog
             (scope,title_i18n,description_i18n,consent_required,tenant_disableable,reconfirm_each_time)
           VALUES ('fixture.reconfirm','{{}}','{{}}',true,true,true);
         UPDATE mp_miniapp.miniapp SET approved_scopes = ARRAY['im.session','fixture.reconfirm']
           WHERE id = '{miniapp}';"
    )).unwrap();
    let (runtime, kms) = developer_webhook_dependencies(&pool);
    let tenant_keys =
        TenantKeyService::new(pool.clone(), kms.clone(), "local:test-consent-webhook");
    let app = oauth_app!(verifier, runtime, tenant_keys);
    let request = json!({"client_id": developer, "scope": "im.session fixture.reconfirm",
                         "code_challenge": CHALLENGE, "code_challenge_method": "S256"});

    for approved_scopes in [
        json!(["im.session", "fixture.reconfirm"]),
        json!(["fixture.reconfirm"]),
    ] {
        let (status, response) = authorize!(&app, session, request);
        assert_eq!(status, 200, "{response}");
        let reference = response["data"]["consent_ref"].as_str().unwrap();
        let approved = decide_consent!(&app, session, reference, "approve", approved_scopes);
        let body: Value = test::read_body_json(approved).await;
        assert_eq!(body["data"]["status"], "code", "{body}");
    }

    let key = TenantKeyService::new(pool, kms, "local:test-consent-webhook")
        .get_or_init(tenant)
        .await
        .unwrap();
    let expected =
        mp_kernel::identity_derivation::openid(key.expose(), user.as_bytes(), miniapp.as_bytes());
    let check = diesel::sql_query(format!(
        "SELECT EXISTS (SELECT 1 FROM mp_auth.openid_mapping
           WHERE user_id = '{user}' AND miniapp_id = '{miniapp}' AND openid = '{expected}')
         AND (SELECT array_agg(client_id ORDER BY client_id) FROM mp_notify.webhook_delivery
             WHERE tenant_id = '{tenant}' AND event = 'user.authorized' AND state = 'pending'
               AND payload = jsonb_build_object('openid', '{expected}', 'scopes',
                          ARRAY['fixture.reconfirm','im.session']))
              = ARRAY['{developer}','{developer}.sandbox']
         AND (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id = '{tenant}') = 2 AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(
        check.ok,
        "each subscribed client receives one event with the durable OpenID and effective scopes"
    );
}

/// A failed webhook insert rolls back consent, the subject mapping, code and analytics.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_roll_back_developer_consent_when_webhook_insert_fails() {
    let Fixture {
        mut owner,
        tenant,
        user,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    owner.batch_execute(&format!(
        "DELETE FROM mp_auth.consent WHERE user_id = '{user}' AND miniapp_id = '{miniapp}';
         INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events)
         VALUES ('{tenant}','{miniapp}','production','{developer}','https://fixture.invalid/notify',ARRAY['user.authorized']);
         REVOKE INSERT ON mp_notify.webhook_delivery FROM mp_auth_app;"
    )).unwrap();
    let (runtime, kms) = developer_webhook_dependencies(&pool);
    let tenant_keys = TenantKeyService::new(pool, kms, "local:test-consent-webhook");
    let app = oauth_app!(verifier, runtime, tenant_keys);
    let request = json!({"client_id": developer, "scope": "im.session", "code_challenge": CHALLENGE,
                         "code_challenge_method": "S256"});
    let (status, response) = authorize!(&app, session, request);
    assert_eq!(status, 200, "{response}");
    let reference = response["data"]["consent_ref"].as_str().unwrap();
    let failed = decide_consent!(&app, session, reference, "approve", json!(["im.session"]));
    assert_eq!(failed.status(), 503);
    let check = diesel::sql_query(format!(
        "SELECT NOT EXISTS (SELECT 1 FROM mp_auth.consent WHERE tenant_id = '{tenant}')
           AND NOT EXISTS (SELECT 1 FROM mp_auth.authorization_code WHERE tenant_id = '{tenant}')
           AND NOT EXISTS (SELECT 1 FROM mp_auth.openid_mapping WHERE user_id = '{user}' AND miniapp_id = '{miniapp}')
           AND NOT EXISTS (SELECT 1 FROM mp_notify.webhook_delivery WHERE tenant_id = '{tenant}')
           AND NOT EXISTS (SELECT 1 FROM mp_analytics.analytics_outbox WHERE tenant_id = '{tenant}') AS ok"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(check.ok);

    owner
        .batch_execute("GRANT INSERT ON mp_notify.webhook_delivery TO mp_auth_app")
        .unwrap();
    let (status, response) = authorize!(&app, session, request);
    assert_eq!(status, 200, "{response}");
    let fresh_reference = response["data"]["consent_ref"].as_str().unwrap();
    assert_ne!(fresh_reference, reference);
    let approved = decide_consent!(
        &app,
        session,
        fresh_reference,
        "approve",
        json!(["im.session"])
    );
    assert_eq!(approved.status(), 200);
}

/// Rechecks the callback registration at approval time and leaves no durable side effects on rejection.
#[cfg(feature = "redis-cache")]
#[actix_web::test]
async fn should_reject_consent_when_the_registered_redirect_changes() {
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::surfaces::device_challenge::DeviceChallengeRuntime;

    let Fixture {
        mut owner,
        tenant,
        user,
        miniapp,
        client_id,
        session,
        pool,
        verifier,
        ..
    } = fixture();
    let developer = client_id.strip_suffix(".sdk").unwrap();
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id,redirect_uris)
             VALUES ('{tenant}','{miniapp}','production','{developer}',ARRAY['https://app.example.test/return']);
         DELETE FROM mp_auth.consent WHERE user_id = '{user}' AND miniapp_id = '{miniapp}';"
    )).unwrap();
    let address = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    let prefix = format!("mp:developer-consent:{}:", Uuid::new_v4());
    let cache =
        CacheClient::open(&address, CacheKeyspace::new("test", Some(&prefix)).unwrap()).unwrap();
    let runtime = DeviceChallengeRuntime::new(pool, cache, None, Arc::new(SystemClock));
    let app = oauth_app!(verifier, runtime);

    let (status, response) = authorize!(
        &app,
        session,
        json!({"client_id": developer,
        "scope": "im.session", "redirect_uri": "https://app.example.test/return",
        "code_challenge": CHALLENGE, "code_challenge_method": "S256"})
    );
    assert_eq!(status, 200, "{response}");
    let reference = response["data"]["consent_ref"].as_str().unwrap();
    owner.batch_execute(&format!(
        "UPDATE mp_auth.oauth_client SET redirect_uris = ARRAY['https://app.example.test/replacement']
         WHERE tenant_id = '{tenant}' AND client_id = '{developer}'"
    )).unwrap();
    let rejected = decide_consent!(&app, session, reference, "approve", json!(["im.session"]));
    let body: Value = test::read_body_json(rejected).await;
    assert_eq!(body["code"], 3411, "{body}");
    assert!(diesel::sql_query(format!(
        "SELECT NOT EXISTS (SELECT 1 FROM mp_auth.consent WHERE tenant_id = '{tenant}')
          AND NOT EXISTS (SELECT 1 FROM mp_auth.authorization_code WHERE tenant_id = '{tenant}')
          AND NOT EXISTS (SELECT 1 FROM mp_analytics.analytics_outbox WHERE tenant_id = '{tenant}') AS ok"
    )).get_result::<Check>(&mut owner).unwrap().ok);
}

/// Creates an OAuth wire form with an independent PKCE verifier.
fn token_request(
    session: &OpaqueToken,
    client: &str,
    code: &str,
    verifier: &str,
) -> actix_http::Request {
    test::TestRequest::post()
        .uri("/oauth2/token")
        .insert_header(("Authorization", format!("Device {}", session.expose())))
        .set_form([
            ("client_id", client),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", verifier),
        ])
        .to_request()
}

/// The Auth role issues an independent code for the app's approved SDK sub-client.
#[actix_web::test]
async fn should_issue_hash_only_sdk_code_for_a_consented_device() {
    let Fixture {
        mut owner,
        tenant,
        user,
        device,
        miniapp,
        client_id,
        session,
        verifier,
        ..
    } = fixture();
    let app = oauth_app!(verifier);
    let challenge = CHALLENGE;
    let request = json!({
        "client_id": client_id, "scope": "im.session im.session",
        "code_challenge": challenge, "code_challenge_method": "S256", "prompt": "none",
        "nonce": "sdk-nonce", "state": "sdk-state"
    });
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/oauth2/authorize")
            .insert_header(("Authorization", format!("Device {}", session.expose())))
            .set_json(&request)
            .to_request(),
    )
    .await;
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.headers().get("Cache-Control").unwrap(), "no-store");
    let response: Value = test::read_body_json(response).await;
    assert_eq!(response["data"]["status"], "code");
    assert_eq!(response["data"]["state"], "sdk-state");
    assert_eq!(response["data"]["expires_in"], 60);
    let code = response["data"]["code"].as_str().unwrap();
    assert!(code.starts_with("mpac_"));
    assert_eq!(code.len(), 48);
    let check = diesel::sql_query(format!(
        "SELECT EXISTS (
            SELECT 1 FROM mp_auth.authorization_code
            WHERE tenant_id = '{tenant}' AND user_id = '{user}' AND device_key_id = '{device}'
              AND client_id = '{client_id}' AND code_hash = sha256(convert_to($1, 'UTF8'))
              AND code_challenge = '{challenge}' AND scopes = ARRAY['im.session']
              AND state = 'issued' AND redirect_uri IS NULL AND nonce = 'sdk-nonce'
              AND expires_at - created_at = interval '60 seconds'
        ) AS ok"
    ))
    .bind::<diesel::sql_types::Text, _>(code)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(check.ok);

    let exchange =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    assert_eq!(exchange.status().as_u16(), 200);
    assert_eq!(exchange.headers().get("Cache-Control").unwrap(), "no-store");
    assert_eq!(exchange.headers().get("Pragma").unwrap(), "no-cache");
    let exchange: Value = test::read_body_json(exchange).await;
    assert_eq!(exchange["token_type"], "Bearer");
    assert_eq!(exchange["expires_in"], 900);
    assert_eq!(exchange["scope"], "im.session");
    assert!(exchange.get("refresh_token").is_none());
    assert!(exchange.get("id_token").is_none());
    let access = exchange["access_token"].as_str().unwrap();
    assert!(OpaqueToken::presented_hash(TokenPrefix::AccessToken, access).is_some());
    let stored = diesel::sql_query(format!(
        "SELECT EXISTS (
           SELECT 1 FROM mp_auth.access_token a
           JOIN mp_auth.authorization_code c ON c.tenant_id = a.tenant_id AND c.user_id = a.user_id
           WHERE a.tenant_id = '{tenant}' AND a.user_id = '{user}' AND a.client_id = '{client_id}'
             AND a.kind = 'user' AND a.scopes = ARRAY['im.session'] AND a.refresh_family_id IS NULL
             AND a.token_hash = sha256(convert_to($1, 'UTF8'))
             AND a.expires_at - a.created_at = interval '900 seconds'
             AND c.code_hash = sha256(convert_to($2, 'UTF8')) AND c.state = 'consumed'
        ) AS ok"
    ))
    .bind::<diesel::sql_types::Text, _>(access)
    .bind::<diesel::sql_types::Text, _>(code)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(stored.ok);

    let mut malformed = request.clone();
    malformed["code_challenge_method"] = json!("plain");
    let (_, denial) = authorize!(&app, session, malformed);
    assert_eq!(denial["code"], 3411);
    assert_eq!(denial["details"]["reason"], "pkce_method");

    let mut wrong_scope = request.clone();
    wrong_scope["scope"] = json!("im.session unknown.scope");
    let (_, denial) = authorize!(&app, session, wrong_scope);
    assert_eq!(denial["code"], 3412);
    assert_eq!(denial["details"]["scopes"], json!(["unknown.scope"]));

    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.consent SET revoked_at = now()
            WHERE tenant_id = '{tenant}' AND miniapp_id = '{miniapp}';"
        ))
        .unwrap();
    let (_, denial) = authorize!(&app, session, request);
    assert_eq!(denial["code"], 3413);
    assert_eq!(denial["details"]["scopes"], json!(["im.session"]));

    owner
        .batch_execute(&format!(
            "INSERT INTO mp_saas.tenant_settings (tenant_id, auth_policy)
             VALUES ('{tenant}', jsonb_build_object('disabled_scopes', ARRAY['im.session']));"
        ))
        .unwrap();
    let (_, denial) = authorize!(&app, session, request);
    assert_eq!(denial["code"], 3412);
    assert_eq!(denial["details"]["scopes"], json!(["im.session"]));

    owner
        .batch_execute(&format!(
            "UPDATE mp_release.miniapp_host_binding SET state = 'revoked'
            WHERE tenant_id = '{tenant}' AND miniapp_id = '{miniapp}';"
        ))
        .unwrap();
    let (_, denial) = authorize!(&app, session, request);
    assert_eq!(denial["code"], 3410);
    assert_eq!(denial["details"]["reason"], "app_unavailable");

    owner
        .batch_execute(&format!(
            "UPDATE mp_release.miniapp_host_binding SET state = 'approved'
            WHERE tenant_id = '{tenant}' AND miniapp_id = '{miniapp}';
         UPDATE mp_auth.device_session SET user_id = NULL WHERE device_key_id = '{device}';"
        ))
        .unwrap();
    let (status, login) = authorize!(&app, session, request);
    assert_eq!(status, 200);
    assert_eq!(login["data"]["status"], "login_required");
    assert_eq!(login["data"]["user_source"], "native");
    assert!(login["data"].get("code").is_none());

    owner
        .batch_execute(&format!(
        "UPDATE mp_auth.device_session SET revoked_at = now() WHERE device_key_id = '{device}';"
    ))
        .unwrap();
    let (_, denial) = authorize!(&app, session, request);
    assert_eq!(denial["code"], 3414);
    let unchanged = diesel::sql_query(format!(
        "SELECT count(*) = 1 AS ok FROM mp_auth.authorization_code WHERE tenant_id = '{tenant}'"
    ))
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(unchanged.ok);
}

/// Keeps the authorization code redeemable when the Auth outbox cannot accept issuance.
#[actix_web::test]
async fn should_roll_back_sdk_token_and_keep_code_issued_on_outbox_failure() {
    let Fixture {
        mut owner,
        tenant,
        client_id,
        session,
        verifier,
        ..
    } = fixture();
    let app = oauth_app!(verifier);
    let (status, response) = authorize!(
        &app,
        session,
        json!({
            "client_id": client_id, "scope": "im.session",
            "code_challenge": CHALLENGE, "code_challenge_method": "S256"
        })
    );
    assert_eq!(status, 200, "{response}");
    let code = response["data"]["code"].as_str().expect("SDK code");
    owner
        .batch_execute("REVOKE INSERT ON mp_analytics.analytics_outbox FROM mp_auth_app")
        .unwrap();

    let denied =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    assert_eq!(denied.status().as_u16(), 503);
    let state = diesel::sql_query(format!(
        "SELECT
          (SELECT count(*) = 1 FROM mp_auth.authorization_code
           WHERE tenant_id = '{tenant}' AND state = 'issued')
          AND NOT EXISTS (SELECT 1 FROM mp_auth.access_token WHERE tenant_id = '{tenant}')
          AND NOT EXISTS (SELECT 1 FROM mp_analytics.analytics_outbox
                          WHERE tenant_id = '{tenant}' AND event = 'TokenIssued') AS ok"
    ))
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(state.ok);

    owner
        .batch_execute("GRANT INSERT ON mp_analytics.analytics_outbox TO mp_auth_app")
        .unwrap();
    let retried =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    assert_eq!(retried.status().as_u16(), 200);
}

/// Rejects a different device and PKCE proof, and revokes the token chain on a real replay.
#[actix_web::test]
async fn should_enforce_single_use_and_revoke_origin_tokens_on_sdk_code_replay() {
    let Fixture {
        mut owner,
        tenant,
        host,
        user,
        device,
        miniapp,
        client_id,
        session,
        verifier,
        ..
    } = fixture();
    #[cfg(feature = "redis-cache")]
    let (app, mut redis) = {
        let (invalidator, redis) = grant_cache().await;
        (oauth_app!(verifier, invalidator), redis)
    };
    #[cfg(not(feature = "redis-cache"))]
    let app = oauth_app!(verifier);
    let other_session = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let other_device = Uuid::now_v7();
    let other_digest = hex::encode(other_session.hash());
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key, user_id)
             VALUES ('{other_device}', '{tenant}', '{host}', decode(repeat('03',32),'hex'),
                     decode(repeat('04',32),'hex'), '{user}');
         INSERT INTO mp_auth.device_session (token_hash, tenant_id, device_key_id, user_id, expires_at)
             VALUES (decode('{other_digest}','hex'), '{tenant}', '{other_device}', '{user}', now() + interval '1 hour');"
    )).unwrap();
    enable_offline_access(&mut owner, tenant, miniapp);

    let mut payload = json!({
        "client_id":client_id, "scope":"im.session",
        "code_challenge":CHALLENGE, "code_challenge_method":"S256", "prompt":"none"
    });
    let (_, response) = authorize!(&app, session, payload);
    let code = response["data"]["code"].as_str().unwrap();
    let denied = test::call_service(
        &app,
        token_request(&other_session, &client_id, code, VERIFIER),
    )
    .await;
    let denied: Value = test::read_body_json(denied).await;
    assert_eq!(denied["details"]["reason"], "invalid_code");
    let other_client = format!(
        "{}.sdk",
        PublicIdKind::MiniApp.encode(Uuid::now_v7().as_u128())
    );
    let denied =
        test::call_service(&app, token_request(&session, &other_client, code, VERIFIER)).await;
    let denied: Value = test::read_body_json(denied).await;
    assert_eq!(denied["details"]["reason"], "invalid_code");

    let accepted =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    assert_eq!(accepted.status().as_u16(), 200);
    let accepted: Value = test::read_body_json(accepted).await;
    let access = accepted["access_token"].as_str().unwrap();
    #[cfg(feature = "redis-cache")]
    let address = seed_access_hint(&mut redis, &accepted).await;
    #[cfg(feature = "redis-cache")]
    {
        let denied = test::call_service(
            &app,
            token_request(&other_session, &client_id, code, VERIFIER),
        )
        .await;
        let denied: Value = test::read_body_json(denied).await;
        assert_eq!(denied["details"]["reason"], "invalid_code");
        assert!(has_access_hint(&mut redis, &address).await);
    }
    let replay =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    let replay: Value = test::read_body_json(replay).await;
    assert_eq!(replay["code"], 3411);
    assert_eq!(replay["error"], "invalid_grant");
    assert_eq!(replay["details"]["reason"], "code_reused");
    #[cfg(feature = "redis-cache")]
    assert!(
        !has_access_hint(&mut redis, &address).await,
        "SDK code replay must evict the revoked access hint before returning"
    );
    let single_revoked = diesel::sql_query(
        "SELECT revoked_at IS NOT NULL AND refresh_family_id IS NULL AS ok
         FROM mp_auth.access_token WHERE token_hash = sha256(convert_to($1, 'UTF8'))",
    )
    .bind::<diesel::sql_types::Text, _>(access)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(single_revoked.ok);

    let (_, response) = authorize!(&app, session, payload);
    let code = response["data"]["code"].as_str().unwrap();
    let bad_proof = "A".repeat(43);
    let refused =
        test::call_service(&app, token_request(&session, &client_id, code, &bad_proof)).await;
    let refused: Value = test::read_body_json(refused).await;
    assert_eq!(refused["details"]["reason"], "pkce_mismatch");
    let burned =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    let burned: Value = test::read_body_json(burned).await;
    assert_eq!(burned["details"]["reason"], "code_reused");

    payload["scope"] = json!("im.session offline_access");
    let (_, response) = authorize!(&app, session, payload);
    let code = response["data"]["code"].as_str().unwrap();
    let request = || token_request(&session, &client_id, code, VERIFIER);
    let (a, b) = futures_util::join!(
        test::call_service(&app, request()),
        test::call_service(&app, request())
    );
    let (success, failure) = if a.status().is_success() {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(success.status().as_u16(), 200);
    assert_eq!(failure.status().as_u16(), 400);
    let failure: Value = test::read_body_json(failure).await;
    assert_eq!(failure["details"]["reason"], "code_reused");
    let success: Value = test::read_body_json(success).await;
    let refresh = success["refresh_token"].as_str().unwrap();
    assert!(refresh.starts_with("mprt_"));
    let revoked = diesel::sql_query(format!(
        "SELECT EXISTS (
            SELECT 1 FROM mp_auth.refresh_family f
            JOIN mp_auth.refresh_token r ON r.family_id = f.id
            JOIN mp_auth.access_token a ON a.refresh_family_id = f.id
            JOIN mp_auth.authorization_code c ON c.id = f.origin_code_id
            WHERE f.tenant_id = '{tenant}' AND f.device_key_id = '{device}' AND f.generation = 0
              AND c.code_hash = sha256(convert_to($1, 'UTF8')) AND f.state = 'revoked'
              AND f.revoked_reason = 'code_reuse' AND a.revoked_at IS NOT NULL
              AND f.absolute_expires_at - f.created_at = interval '2160 hours'
              AND r.expires_at - r.created_at = interval '720 hours'
              AND r.token_hash = sha256(convert_to($2, 'UTF8'))
              AND a.origin_code_id = c.id
         ) AS ok"
    ))
    .bind::<diesel::sql_types::Text, _>(code)
    .bind::<diesel::sql_types::Text, _>(refresh)
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(revoked.ok);
    let counted = diesel::sql_query(format!(
        "SELECT count(*) = 2 AS ok FROM mp_analytics.analytics_outbox
         WHERE tenant_id = '{tenant}' AND event = 'TokenIssued'
           AND payload ->> 'grant' = 'authorization_code'
           AND NOT (payload ?| ARRAY['token','access_token','refresh_token','code','verifier','user_id'])"
    )).get_result::<Check>(&mut owner).unwrap();
    assert!(counted.ok);
}

/// Returns a plan and consent that authorize offline renewal for the fixture app.
fn enable_offline_access(owner: &mut PgConnection, tenant: Uuid, miniapp: Uuid) {
    let plan = Uuid::now_v7();
    owner.batch_execute(&format!(
        "INSERT INTO mp_saas.tenant_plan (id, name, auth_tier) VALUES ('{plan}', 'SDK Offline', 'standard');
         UPDATE public.tenants SET plan_id = '{plan}' WHERE id = '{tenant}';
         UPDATE mp_miniapp.miniapp SET approved_scopes = ARRAY['im.session','offline_access'] WHERE id = '{miniapp}';
         UPDATE mp_auth.consent SET scopes = ARRAY['im.session','offline_access'] WHERE miniapp_id = '{miniapp}';
         INSERT INTO mp_auth.scope_catalog
            (scope, title_i18n, description_i18n, consent_required, tenant_disableable, min_auth_tier)
             VALUES ('offline_access', '{{}}', '{{}}', true, true, 'standard') ON CONFLICT (scope) DO NOTHING;"
    )).unwrap();
}

/// Creates a URL-encoded refresh request for the same public client, with optional downscoping.
fn refresh_request(
    session: &OpaqueToken,
    client: &str,
    refresh: &str,
    scope: Option<&str>,
) -> actix_http::Request {
    let mut fields = vec![
        ("client_id", client),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh),
    ];
    if let Some(scope) = scope {
        fields.push(("scope", scope));
    }
    test::TestRequest::post()
        .uri("/oauth2/token")
        .insert_header(("Authorization", format!("Device {}", session.expose())))
        .set_form(fields)
        .to_request()
}

/// An allowed device can rotate a refresh credential through the catalog endpoint.
#[actix_web::test]
async fn should_rotate_the_sdk_refresh_token_and_keep_one_current_generation() {
    let Fixture {
        mut owner,
        tenant,
        device,
        miniapp,
        user,
        client_id,
        session,
        verifier,
        ..
    } = fixture();
    enable_offline_access(&mut owner, tenant, miniapp);
    #[cfg(feature = "redis-cache")]
    let (app, mut redis) = {
        let (invalidator, redis) = grant_cache().await;
        (oauth_app!(verifier, invalidator), redis)
    };
    #[cfg(not(feature = "redis-cache"))]
    let app = oauth_app!(verifier);
    let payload = json!({
        "client_id":client_id, "scope":"im.session offline_access",
        "code_challenge":CHALLENGE, "code_challenge_method":"S256", "prompt":"none"
    });
    let (status, response) = authorize!(&app, session, payload);
    assert_eq!(status, 200);
    let code = response["data"]["code"].as_str().unwrap();
    let exchange =
        test::call_service(&app, token_request(&session, &client_id, code, VERIFIER)).await;
    assert_eq!(exchange.status().as_u16(), 200);
    let exchange: Value = test::read_body_json(exchange).await;
    let old = exchange["refresh_token"].as_str().unwrap();

    let rotated = test::call_service(
        &app,
        refresh_request(&session, &client_id, old, Some("im.session")),
    )
    .await;
    assert_eq!(rotated.status().as_u16(), 200);
    assert_eq!(rotated.headers().get("Cache-Control").unwrap(), "no-store");
    let rotated: Value = test::read_body_json(rotated).await;
    assert_eq!(rotated["scope"], "im.session");
    assert_eq!(rotated["token_type"], "Bearer");
    assert_eq!(rotated["expires_in"], 900);
    let new = rotated["refresh_token"].as_str().unwrap();
    assert!(OpaqueToken::presented_hash(TokenPrefix::RefreshToken, new).is_some());
    assert_ne!(new, old);
    assert_ne!(rotated["access_token"], exchange["access_token"]);
    let checked = diesel::sql_query(format!(
        "SELECT EXISTS (
          SELECT 1 FROM mp_auth.refresh_family f
          JOIN mp_auth.refresh_token old ON old.family_id = f.id
          JOIN mp_auth.refresh_token next ON next.family_id = f.id
          JOIN mp_auth.access_token a ON a.refresh_family_id = f.id AND a.generation = f.generation
          WHERE f.tenant_id = '{tenant}' AND f.device_key_id = '{device}' AND f.state = 'active'
            AND old.token_hash = sha256(convert_to($1, 'UTF8')) AND old.generation = 0
            AND old.used_at IS NOT NULL AND f.generation = 1 AND next.generation = 1
            AND f.sdk_scopes = ARRAY['im.session']
            AND next.token_hash = sha256(convert_to($2, 'UTF8')) AND next.used_at IS NULL
            AND next.expires_at = least(next.created_at + interval '720 hours', f.absolute_expires_at)
            AND a.scopes = ARRAY['im.session'] AND a.origin_code_id = f.origin_code_id
        ) AS ok"
    )).bind::<diesel::sql_types::Text, _>(old)
       .bind::<diesel::sql_types::Text, _>(new)
       .get_result::<Check>(&mut owner).unwrap();
    assert!(checked.ok);

    let client = format!("{client_id}.webhook");
    owner.batch_execute(&format!(
        "INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id, webhook_url, webhook_events)
            VALUES ('{tenant}', '{miniapp}', 'production', '{client}',
                'https://fixture.example.test/notify', ARRAY['authorization.revoked']);
         INSERT INTO mp_auth.openid_mapping (user_id, miniapp_id, openid)
            VALUES ('{user}', '{miniapp}', 'o_sdk_fixture_user');
         UPDATE mp_auth.consent SET revoked_at = now() WHERE miniapp_id = '{miniapp}';"
    )).unwrap();
    let denied = test::call_service(&app, refresh_request(&session, &client_id, new, None)).await;
    let denied: Value = test::read_body_json(denied).await;
    assert_eq!(denied["code"], 3414);
    owner
        .batch_execute(&format!(
            "UPDATE mp_auth.consent SET revoked_at = NULL WHERE miniapp_id = '{miniapp}';
         UPDATE mp_auth.refresh_family SET absolute_expires_at = now() + interval '30 seconds'
            WHERE tenant_id = '{tenant}' AND device_key_id = '{device}';"
        ))
        .unwrap();

    let expanded = test::call_service(
        &app,
        refresh_request(&session, &client_id, new, Some("im.session offline_access")),
    )
    .await;
    let expanded: Value = test::read_body_json(expanded).await;
    assert_eq!(expanded["code"], 3412);

    #[cfg(feature = "redis-cache")]
    let addresses = [
        seed_access_hint(&mut redis, &exchange).await,
        seed_access_hint(&mut redis, &rotated).await,
    ];
    let (first, second) = futures_util::join!(
        test::call_service(&app, refresh_request(&session, &client_id, new, None)),
        test::call_service(&app, refresh_request(&session, &client_id, new, None)),
    );
    let (success, reuse) = if first.status().is_success() {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(success.status().as_u16(), 200);
    assert_eq!(reuse.status().as_u16(), 401);
    let success: Value = test::read_body_json(success).await;
    assert_eq!(success["scope"], "im.session");
    assert!((1..=30).contains(&success["expires_in"].as_i64().unwrap()));
    let reuse: Value = test::read_body_json(reuse).await;
    assert_eq!(reuse["code"], 3415);
    assert_eq!(reuse["error"], "invalid_grant");
    #[cfg(feature = "redis-cache")]
    for address in &addresses {
        assert!(
            !has_access_hint(&mut redis, address).await,
            "SDK refresh reuse must evict the cached access tokens of prior generations"
        );
    }
    let third = success["refresh_token"].as_str().unwrap();
    let denied = test::call_service(&app, refresh_request(&session, &client_id, third, None)).await;
    let denied: Value = test::read_body_json(denied).await;
    assert_eq!(denied["code"], 3414);

    let revoked = diesel::sql_query(format!(
        "SELECT EXISTS (
           SELECT 1 FROM mp_auth.refresh_family f
           JOIN mp_auth.refresh_token r ON r.family_id = f.id AND r.generation = f.generation
           JOIN mp_auth.access_token a ON a.refresh_family_id = f.id AND a.generation = f.generation
           WHERE f.tenant_id = '{tenant}' AND f.generation = 2 AND f.state = 'revoked'
             AND f.revoked_reason = 'reuse' AND f.sdk_scopes = ARRAY['im.session']
             AND r.token_hash = sha256(convert_to($1, 'UTF8'))
             AND r.expires_at = f.absolute_expires_at AND a.expires_at = f.absolute_expires_at
             AND NOT EXISTS (SELECT 1 FROM mp_auth.access_token t
                    WHERE t.refresh_family_id = f.id AND t.revoked_at IS NULL)
         ) AND (
           SELECT count(*) = 1 FROM mp_notify.webhook_delivery
           WHERE tenant_id = '{tenant}' AND client_id = '{client}' AND event = 'authorization.revoked'
             AND payload = jsonb_build_object('reason','refresh_reuse','openid','o_sdk_fixture_user')
         ) AS ok"
    )).bind::<diesel::sql_types::Text, _>(third).get_result::<Check>(&mut owner).unwrap();
    assert!(revoked.ok);
    assert_refresh_alert_samples!(&app, "2");
}

/// Token grants share the per-client quota even when the request source changes.
#[actix_web::test]
async fn should_reject_the_301st_request_for_one_verified_sdk_client() {
    let Fixture {
        client_id,
        session,
        verifier,
        ..
    } = fixture();
    let app = oauth_app!(verifier);
    let unknown_code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
    for index in 0..300 {
        let request = test::TestRequest::post()
            .uri("/oauth2/token")
            .peer_addr(std::net::SocketAddr::from((
                [198, 51, 100, (index % 250 + 1) as u8],
                9000,
            )))
            .insert_header(("Authorization", format!("Device {}", session.expose())))
            .set_form([
                ("client_id", client_id.as_str()),
                ("grant_type", "authorization_code"),
                ("code", unknown_code.expose()),
                ("code_verifier", VERIFIER),
            ])
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), 400);
    }
    let unknown_refresh = OpaqueToken::generate(TokenPrefix::RefreshToken).unwrap();
    let response = test::call_service(
        &app,
        refresh_request(&session, &client_id, unknown_refresh.expose(), None),
    )
    .await;
    assert_eq!(response.status().as_u16(), 429);
    assert!(response.headers().contains_key("Retry-After"));
    assert_eq!(response.headers().get("RateLimit-Limit").unwrap(), "300");
    let response: Value = test::read_body_json(response).await;
    assert_eq!(response["code"], 1005);
    assert_eq!(response["error"], "slow_down");
}
