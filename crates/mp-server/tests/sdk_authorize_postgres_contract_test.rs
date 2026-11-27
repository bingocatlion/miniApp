//! OAuth authorization codes issued to the device-bound SDK sub-client.
#![cfg(feature = "diesel-backend")]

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
    roles::Surface,
    surfaces::{self, device_session::DeviceSessionVerifier},
    worker::SystemClock,
};
use serde_json::{json, Value};
use uuid::Uuid;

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

/// The Auth role issues an independent code for the app's approved SDK sub-client.
#[actix_web::test]
async fn should_issue_hash_only_sdk_code_for_a_consented_device() {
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
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(DeviceSessionVerifier::new(
                pool,
                Arc::new(SystemClock),
            )))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::OAuth]),
                    &surfaces::SurfaceChains::offline(),
                    surfaces::mount_all,
                );
            }),
    )
    .await;
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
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
