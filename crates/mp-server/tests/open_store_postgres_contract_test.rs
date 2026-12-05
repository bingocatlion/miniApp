//! Open Store synchronization against a migrated database and a restricted service login.
#![cfg(feature = "miniapp-sdk-oauth")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{collections::BTreeSet, sync::Arc};

use actix_web::{test, web, App};
use diesel::{connection::SimpleConnection, prelude::*, r2d2::ConnectionManager};
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use mp_server::{
    db::DbPool,
    idempotency::{store::PgIdempotencyStore, IdempotencyDeps},
    middleware::RequestIdMiddleware,
    roles::Surface,
    surfaces::{self, oauth_jwks::JwksRuntime, SurfaceChains},
    worker::SystemClock,
};
use serde_json::{json, Value};
use uuid::Uuid;

const HOST: &str = "store.fixture.test";
const OTHER_HOST: &str = "other-store.fixture.test";

/// Commits and replays writes, preserves conflicts and deletion, and isolates the caller's Store.
#[actix_web::test]
async fn syncs_owned_store_changes_under_live_oauth_authority() {
    let database = pg_test_db::fresh_database_url("open_store");
    let mut owner = PgConnection::establish(&database).unwrap();
    let tenant = Uuid::new_v4();
    let other_tenant = Uuid::new_v4();
    let org = Uuid::new_v4();
    let app = Uuid::new_v4();
    let other_app = Uuid::new_v4();
    let user = Uuid::new_v4();
    let other_user = Uuid::new_v4();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let other_ref = PublicIdKind::MiniApp.encode(other_app.as_u128());
    let token = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let second_user = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let second_app = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let unscoped = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let role = format!("mp_store_{}", Uuid::new_v4().simple());
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app, mp_file_app TO {role};
         INSERT INTO public.tenants (id, name, domain) VALUES
            ('{tenant}', 'Store fixture', '{HOST}'), ('{other_tenant}', 'Other Store fixture', '{OTHER_HOST}');
         INSERT INTO mp_saas.tenant_domain (tenant_id, kind, domain, state, verify_token) VALUES
            ('{tenant}', 'auth_issuer', '{HOST}', 'active', 'fixture'),
            ('{other_tenant}', 'auth_issuer', '{OTHER_HOST}', 'active', 'fixture');
         INSERT INTO public.users (id, tenant_id, username, email, password_hash)
            VALUES (506, '{tenant}', 'store-fixture', 'store@example.test', 'fixture');
         INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
            VALUES ('{org}', '{tenant}', 'org-store-fixture', 'Store fixture', 506, 'active');
         INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name, state, approved_scopes) VALUES
            ('{app}', '{tenant}', '{org}', '{app_ref}', 'Store fixture A', 'active', ARRAY['store.sync']),
            ('{other_app}', '{tenant}', '{org}', '{other_ref}', 'Store fixture B', 'active', ARRAY['store.sync']);
         INSERT INTO mp_auth.mp_user (id, tenant_id, user_ref, source) VALUES
            ('{user}', '{tenant}', 'store-user-a', 'native'), ('{other_user}', '{tenant}', 'store-user-b', 'native');
         INSERT INTO mp_auth.consent (tenant_id, user_id, miniapp_id, scopes) VALUES
            ('{tenant}', '{user}', '{app}', ARRAY['store.sync']),
            ('{tenant}', '{other_user}', '{app}', ARRAY['store.sync']),
            ('{tenant}', '{user}', '{other_app}', ARRAY['store.sync']);
         INSERT INTO mp_auth.access_token (token_hash, tenant_id, kind, client_id, user_id, scopes, expires_at) VALUES
            (decode('{}','hex'), '{tenant}', 'user', '{app_ref}.sdk', '{user}', ARRAY['store.sync'], now()+interval '1 hour'),
            (decode('{}','hex'), '{tenant}', 'user', '{app_ref}.sdk', '{other_user}', ARRAY['store.sync'], now()+interval '1 hour'),
            (decode('{}','hex'), '{tenant}', 'user', '{other_ref}.sdk', '{user}', ARRAY['store.sync'], now()+interval '1 hour'),
            (decode('{}','hex'), '{tenant}', 'user', '{app_ref}.sdk', '{user}', ARRAY['openid'], now()+interval '1 hour');",
        hex::encode(token.hash()), hex::encode(second_user.hash()), hex::encode(second_app.hash()), hex::encode(unscoped.hash()),
    )).unwrap();

    let mut login = url::Url::parse(&database).unwrap();
    login.set_username(&role).unwrap();
    login.set_password(None).unwrap();
    let pool = DbPool::builder()
        .max_size(4)
        .build(ConnectionManager::new(login.as_str()))
        .unwrap();
    let chains = SurfaceChains {
        idempotency: Some(Arc::new(IdempotencyDeps::new(
            Arc::new(PgIdempotencyStore::new(pool.clone())),
            b"store-fixture",
        ))),
        ..SurfaceChains::offline()
    };
    let http = test::init_service(
        App::new()
            .app_data(web::Data::new(JwksRuntime::new(
                pool,
                Arc::new(SystemClock),
                None,
            )))
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::Open]),
                    &chains,
                    surfaces::mount_all,
                );
            })
            .wrap(RequestIdMiddleware),
    )
    .await;
    let push = |id: Uuid, body: &Value| {
        test::TestRequest::post()
            .uri("/v1/open/store:push")
            .insert_header(("Host", HOST))
            .insert_header(("Authorization", format!("Bearer {}", token.expose())))
            .insert_header(("X-Request-Id", id.to_string()))
            .set_json(body)
            .to_request()
    };
    let pull_on = |host: &str, bearer: &OpaqueToken, since: i64| {
        test::TestRequest::get()
            .uri(&format!("/v1/open/store?since={since}"))
            .insert_header(("Host", host))
            .insert_header(("Authorization", format!("Bearer {}", bearer.expose())))
            .to_request()
    };
    let pull = |bearer: &OpaqueToken, since: i64| pull_on(HOST, bearer, since);

    let initial =
        json!({"items": [{"key": "settings", "value": {"theme": "dark"}, "base_version": 0}]});
    let request_id = Uuid::now_v7();
    let first = test::call_service(&http, push(request_id, &initial)).await;
    assert_eq!(
        first.status().as_u16(),
        200,
        "the catalog's Store push route must work"
    );
    assert_eq!(first.headers().get("cache-control").unwrap(), "no-store");
    let committed: Value = test::read_body_json(first).await;
    let version = committed["data"]["applied"][0]["version"].as_i64().unwrap();
    let replay = test::call_service(&http, push(request_id, &initial)).await;
    assert_eq!(replay.headers().get("x-idempotent-replay").unwrap(), "true");
    assert_eq!(test::read_body_json::<Value, _>(replay).await, committed);

    let stale = json!({"items":[{"key":"settings","value":"stale","base_version":0}]});
    let collision: Value = test::call_and_read_body_json(&http, push(request_id, &stale)).await;
    assert_eq!(collision["code"], 3900);
    let conflict: Value = test::call_and_read_body_json(&http, push(Uuid::now_v7(), &stale)).await;
    assert_eq!(
        conflict["data"]["conflicts"],
        json!([{"key":"settings","server_version":version,"server_value":{"theme":"dark"}}])
    );

    for bearer in [&second_user, &second_app] {
        let isolated: Value = test::call_and_read_body_json(&http, pull(bearer, 0)).await;
        assert_eq!(isolated["data"]["items"], json!([]));
    }
    let denied: Value = test::call_and_read_body_json(&http, pull(&unscoped, 0)).await;
    assert_eq!(denied["code"], 3419);
    let wrong_issuer: Value =
        test::call_and_read_body_json(&http, pull_on(OTHER_HOST, &token, 0)).await;
    assert_eq!(wrong_issuer["code"], 3414);
    let delete = json!({"items":[{"key":"settings","value":null,"base_version":version}]});
    let deleted: Value = test::call_and_read_body_json(&http, push(Uuid::now_v7(), &delete)).await;
    let deleted_version = deleted["data"]["applied"][0]["version"].as_i64().unwrap();
    assert!(deleted_version > version);
    let change: Value = test::call_and_read_body_json(&http, pull(&token, version)).await;
    assert_eq!(
        change["data"],
        json!({"items":[{"key":"settings","version":deleted_version,"value":null,"deleted":true}],"next_since":deleted_version,"has_more":false})
    );

    let mixed = json!({"items":[
        {"key":"settings","value":"stale","base_version":version},
        {"key":"created","value":true,"base_version":0}
    ]});
    let mixed: Value = test::call_and_read_body_json(&http, push(Uuid::now_v7(), &mixed)).await;
    assert_eq!(
        mixed["data"]["conflicts"],
        json!([{"key":"settings","server_version":deleted_version,"server_value":null}])
    );
    assert_eq!(mixed["data"]["applied"][0]["key"], "created");

    let contender = json!({"items":[{"key":"race","value":true,"base_version":0}]});
    let (first, second) = tokio::join!(
        test::call_and_read_body_json::<_, _, Value>(&http, push(Uuid::now_v7(), &contender)),
        test::call_and_read_body_json::<_, _, Value>(&http, push(Uuid::now_v7(), &contender)),
    );
    let (winner, loser) = if first["data"]["applied"].as_array().unwrap().is_empty() {
        (second, first)
    } else {
        (first, second)
    };
    let race_version = winner["data"]["applied"][0]["version"].as_i64().unwrap();
    assert_eq!(
        loser["data"]["conflicts"],
        json!([{"key":"race","server_version":race_version,"server_value":true}])
    );

    let bulk: Vec<_> = (0..100)
        .map(|i| json!({"key":format!("page-{i}"),"value":"a".repeat(3_072),"base_version":0}))
        .collect();
    let bulk_response: Value =
        test::call_and_read_body_json(&http, push(Uuid::now_v7(), &json!({"items":bulk}))).await;
    assert_eq!(
        bulk_response["data"]["applied"].as_array().unwrap().len(),
        100
    );
    let first_page: Value =
        test::call_and_read_body_json(&http, pull(&token, deleted_version)).await;
    let cursor = first_page["data"]["next_since"].as_i64().unwrap();
    assert_eq!(first_page["data"]["items"].as_array().unwrap().len(), 100);
    assert_eq!(first_page["data"]["has_more"], true);
    let last: Value = test::call_and_read_body_json(&http, pull(&token, cursor)).await;
    assert_eq!(last["data"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(last["data"]["has_more"], false);
    assert_eq!(last["data"]["items"][1]["key"], "page-99");

    for malformed in [
        json!({"items":[{"key":"missing-value","base_version":0}]}),
        json!({"items":[{"key":"too-big","value":"a".repeat(65_536),"base_version":0}]}),
        json!({"items":[{"key":"duplicate","value":true,"base_version":0},{"key":"duplicate","value":false,"base_version":0}]}),
    ] {
        let invalid: Value =
            test::call_and_read_body_json(&http, push(Uuid::now_v7(), &malformed)).await;
        assert_eq!(invalid["code"], 1001);
    }

    owner
        .batch_execute(
            "UPDATE mp_auth.scope_catalog SET deprecated = true WHERE scope = 'store.sync'",
        )
        .unwrap();
    let blocked_replay: Value =
        test::call_and_read_body_json(&http, push(request_id, &initial)).await;
    assert_eq!(blocked_replay["code"], 3419);
}
