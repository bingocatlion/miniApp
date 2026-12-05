//! Signed device and event routes through the production API process.
#![cfg(feature = "diesel-backend")]

#[path = "support/adapter_startup.rs"]
mod adapter_startup;
#[cfg(all(
    feature = "miniapp-distribution",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
#[path = "contract/distribution_hybrid_search.rs"]
mod distribution_hybrid_search;
#[cfg(all(
    feature = "miniapp-distribution",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
#[path = "support/manifest_fixture.rs"]
#[allow(dead_code)] // Search shares release rows without issuing a device token.
mod manifest_fixture;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::time::Duration;
use std::{num::NonZeroU16, path::Path, sync::Arc};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_types::{BigInt, Binary, Bool, Jsonb, Text, Timestamptz, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use ed25519_dalek::{Signer, SigningKey};
use mp_contract::DistEventsBatchRequestEvents;
use mp_kernel::{host_key::GeneratedHostKey, identity_derivation::device_hash, ids::PublicIdKind};
use mp_sdk_core::{
    device_session::DeviceSigner, mini_updates::events::EventFlush, MpConfig, MpSdkBuilder,
    SdkResult,
};
use mp_server::{
    repository::diesel_impl::{
        device_key::DeviceScope,
        device_session::{DeviceSessionProof, DeviceSessionRepository},
    },
    security::{
        host_signature::{sign, HostSignatureRequest},
        kms::{KmsEnvelope, LocalKmsEnvelope},
    },
};
use serde_json::{json, Value};
use uuid::Uuid;

const PATH: &str = "/v1/dist/device:register";
const HOST_WRAP_REF: &str = "local:device-registration-host";
const TENANT_WRAP_REF: &str = "local:device-registration-tenant";
const HOST_SESSION: &str = "/v1/dist/host-sessions:issue";
const ROTATE: &str = "/v1/dist/manifest-token:rotate";
const EVENTS: &str = "/v1/dist/events";

/// Indexed candidates are returned only when their current release is visible to the signed host.
#[cfg(all(
    feature = "miniapp-distribution",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
#[rstest::rstest]
#[case::typesense(
    "TYPESENSE",
    "typesense",
    mp_server::search::config::SearchBackend::Typesense
)]
#[case::meilisearch(
    "MEILISEARCH",
    "meilisearch",
    mp_server::search::config::SearchBackend::Meilisearch
)]
#[tokio::test]
async fn should_return_current_release_when_signed_host_searches_stale_projection(
    #[case] fixture: &str,
    #[case] engine: &str,
    #[case] backend: mp_server::search::config::SearchBackend,
) {
    use mp_server::{
        search::{client::SearchClient, config::SearchConfig, schema::projection_schema},
        search_index::IndexKind,
    };

    // given
    let search_url = std::env::var(format!("MP_TEST_{fixture}_URL")).unwrap();
    assert_eq!(
        reqwest::Url::parse(&search_url).unwrap().host_str(),
        Some("127.0.0.1")
    );
    let search_key = std::env::var(format!("MP_TEST_{fixture}_API_KEY")).unwrap();
    let index = SearchClient::configured(
        SearchConfig::default(),
        backend,
        Some(&search_url),
        Some(&search_key),
    )
    .await
    .unwrap();
    let initialized = adapter_startup::serving_database("dist_search_process");
    let mut database = reqwest::Url::parse(&initialized).unwrap();
    let admin = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
    database.set_username(admin.username()).unwrap();
    database.set_password(admin.password()).unwrap();
    let mut owner = PgConnection::establish(database.as_str()).unwrap();
    let role = format!("dist_search_{}", Uuid::new_v4().simple());
    let (tenant, host, plan) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let (second_host, second_tenant, foreign_host) =
        (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let (visible, delisted, unbound) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let app_ref = PublicIdKind::MiniApp.encode(visible.as_u128());
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_dist_app, mp_identity_app, mp_identity_readonly TO {role};
         GRANT SELECT ON public.__diesel_schema_migrations TO {role};
         INSERT INTO mp_saas.tenant_plan(id,name,search_tier) VALUES ('{plan}','Search','multilingual');
         INSERT INTO public.tenants(id,name,domain,plan_id,default_locale)
           VALUES ('{tenant}','Search','search.example','{plan}','en-US'),
                  ('{second_tenant}','Other','other.example','{plan}','en-US');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
           VALUES ('{host}','{tenant}','search-host','Search',ARRAY['web']),
                  ('{second_host}','{tenant}','second-host','Second',ARRAY['web']),
                  ('{foreign_host}','{second_tenant}','foreign-host','Foreign',ARRAY['web']);"
    )).unwrap();
    let device = manifest_fixture::Device {
        tenant,
        host,
        id: Uuid::nil(),
    };
    for (app, code) in [(visible, 71), (delisted, 72), (unbound, 73)] {
        manifest_fixture::seed_manifest_release(&mut owner, &device, app, "stable", code, "4.0.0");
    }
    owner.batch_execute(&format!(
        "UPDATE mp_miniapp.miniapp SET app_id='{app_ref}', category='weather' WHERE id='{visible}';
         INSERT INTO mp_miniapp.miniapp_i18n(miniapp_id,locale,name) VALUES ('{visible}','ja-JP','天気 予報');
         UPDATE mp_miniapp.miniapp SET listing='delisted' WHERE id='{delisted}';
         DELETE FROM mp_release.miniapp_host_binding WHERE miniapp_id='{unbound}' AND host_app_id='{host}';"
    )).unwrap();
    let prefix = "mp_dist_contract_";
    let locales = ["en-US".into(), "ja-JP".into()];
    let schema = projection_schema(IndexKind::MiniApps, prefix, tenant, 0, &locales).unwrap();
    index.create_index(&schema).await.unwrap();
    index.add_documents(&schema.name, [(visible, 1), (delisted, 100), (unbound, 50)].map(|(id, launches)| json!({
        "id": id, "tenant_id": tenant, "app_id": "stale-index-id", "org_id": "org_fixture",
        "state": "active", "listing": "listed", "name": "Weather", "name_en": "Weather",
        "name_ja": "天気 予報", "tags": [], "host_app_ids": [host],
        "updated_at": 1, "generation": 1, "launch_30d": launches,
    })).to_vec()).await.unwrap();
    index
        .swap_alias(&IndexKind::MiniApps.alias(prefix, tenant), &schema.name)
        .await
        .unwrap();
    database.set_username(&role).unwrap();
    database.set_password(None).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let kms_key = directory.path().join("kms.key");
    std::fs::write(&kms_key, [0x62; 32]).unwrap();
    let icon_contents = b"fixture icon bytes";
    let icon_key = "current-search-icon.png";
    let icon_path = directory
        .path()
        .join("uploads/public")
        .join(mp_server::storage::utils::generate_hash_path(icon_key));
    std::fs::create_dir_all(icon_path.parent().unwrap()).unwrap();
    std::fs::write(icon_path, icon_contents).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    let (key, signing_key) = seed_host_key(&mut owner, &kms, host).await;
    let (second_key, second_signing_key) = seed_host_key(&mut owner, &kms, second_host).await;
    let (foreign_key, foreign_signing_key) = seed_host_key(&mut owner, &kms, foreign_host).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let (mut server, origin) = start_server(
        &client,
        directory.path(),
        database.as_str(),
        &[
            ("KMS_BACKEND", "local"),
            ("KMS_LOCAL_KEY_FILE", kms_key.to_str().unwrap()),
            ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
            ("KMS_TENANT_KEY_WRAP_REF", TENANT_WRAP_REF),
            ("SEARCH_ENGINE", engine),
            ("SEARCH_URL", &search_url),
            ("SEARCH_API_KEY", &search_key),
            ("SEARCH_INDEX_PREFIX", prefix),
            ("APP__STORAGE_TRANSFER__BASE_URL", "http://127.0.0.1"),
            (
                "APP__STORAGE_TRANSFER__SIGNING_KEY",
                "local-search-test-only-signing-key",
            ),
        ],
    )
    .await;

    // when
    let response = client
        .get(search_url_for(
            &origin,
            &key.host_key,
            &signing_key,
            &[("q", "天気"), ("lang", "ja-JP")],
        ))
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    let body = response.json::<Value>().await.unwrap();

    // then
    assert_eq!(status, 200, "{engine}: {body}");
    assert_eq!(
        body["data"]["items"],
        json!([{
            "appId": app_ref, "name": "天気 予報", "icon_url": null, "category": "weather",
            "versionCode": 71, "highlight": [{"text": "天気", "matched": true}, {"text": " 予報", "matched": false}],
        }])
    );
    assert!(body["data"]["next_cursor"].is_null());

    // The cursor consumes indexed positions even when a whole page is stale.
    let lookup = |terms: &[(&str, &str)]| {
        client.get(search_url_for(&origin, &key.host_key, &signing_key, terms))
    };
    let unsigned: Value = client
        .get(format!("{origin}/v1/dist/search?q=Weather"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unsigned["code"], 3400);
    let invalid_limit: Value = lookup(&[("q", "Weather"), ("limit", "101")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(invalid_limit["code"], 1001);
    let first: Value = lookup(&[("q", "天気"), ("limit", "1")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        first["data"]["items"],
        json!([]),
        "ranked delisted app was the first engine candidate on {engine}"
    );
    let cursor = first["data"]["next_cursor"].as_str().unwrap();
    for (other, other_signing_key) in [
        (&second_key, &second_signing_key),
        (&foreign_key, &foreign_signing_key),
    ] {
        let body: Value = client
            .get(search_url_for(
                &origin,
                &other.host_key,
                other_signing_key,
                &[("q", "天気"), ("limit", "1"), ("cursor", cursor)],
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(body["code"], 1004);
    }
    let changed_query: Value = lookup(&[("q", "Weather"), ("limit", "1"), ("cursor", cursor)])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(changed_query["code"], 1004);
    let icon_id = Uuid::now_v7();
    owner
        .batch_execute(&format!(
            "INSERT INTO mp_release.miniapp_host_binding(tenant_id,miniapp_id,host_app_id,state)
             VALUES ('{tenant}','{unbound}','{host}','approved');
             INSERT INTO public.files(id,tenant_id,file_id,original_name,file_size,md5_hash,bucket,storage_path,upload_status,uploader_id)
             VALUES ('{icon_id}','{tenant}','{icon_key}','icon.png',{},repeat('a',32),'public','fixture','completed',100073);
             UPDATE mp_miniapp.miniapp SET icon_file_id='{icon_id}' WHERE id='{unbound}';",
            icon_contents.len(),
        ))
        .unwrap();
    let second: Value = lookup(&[("q", " 天気 "), ("limit", "1"), ("cursor", cursor)])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second["data"]["items"][0]["versionCode"], 73);
    let mut icon =
        reqwest::Url::parse(second["data"]["items"][0]["icon_url"].as_str().unwrap()).unwrap();
    assert_eq!(icon.host_str(), Some("127.0.0.1"));
    assert_eq!(icon.path(), "/api/v1/storage/transfer");
    icon.set_port(reqwest::Url::parse(&origin).unwrap().port())
        .unwrap();
    let downloaded = client
        .get(icon)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(downloaded.as_ref(), icon_contents);
    let cursor = second["data"]["next_cursor"].as_str().unwrap();
    let last: Value = lookup(&[("q", "天気"), ("limit", "1"), ("cursor", cursor)])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(last["data"]["items"][0]["versionCode"], 71);
    assert_eq!(last["data"]["items"][0]["name"], "天気 予報");
    assert!(last["data"]["next_cursor"].is_null());

    let default_language: Value = lookup(&[("q", "Weather")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(default_language["data"]["items"][0]["name"], "English name");
    owner
        .batch_execute(&format!(
            "UPDATE mp_saas.tenant_plan SET search_tier='vector' WHERE id='{plan}'"
        ))
        .unwrap();
    let vector_without_index: Value = lookup(&[("q", "天気")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        vector_without_index["data"]["items"][1]["name"],
        "天気 予報"
    );
    owner
        .batch_execute(&format!(
            "UPDATE mp_saas.tenant_plan SET search_tier='none' WHERE id='{plan}'"
        ))
        .unwrap();
    let plan_disabled: Value = lookup(&[("q", "Weather")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(plan_disabled["code"], 3500);
    owner
        .batch_execute(&format!(
            "UPDATE mp_saas.tenant_plan SET search_tier='keyword' WHERE id='{plan}'"
        ))
        .unwrap();
    let keyword_only: Value = lookup(&[("q", "天気"), ("lang", "ja-JP")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(keyword_only["data"]["items"], json!([]));
    index.delete_index(&schema.name).await.unwrap();
    let unavailable: Value = lookup(&[("q", "Weather")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(unavailable["code"], 3501);
    server.kill().await.unwrap();
}

/// Signs a real distribution query so tests exercise the normal query-signature path.
#[cfg(all(
    feature = "miniapp-distribution",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
fn search_url_for(
    origin: &str,
    key: &str,
    signing_key: &[u8; 32],
    params: &[(&str, &str)],
) -> reqwest::Url {
    let path = "/v1/dist/search";
    let mut url = reqwest::Url::parse(&format!("{origin}{path}")).unwrap();
    let timestamp = Utc::now().timestamp().to_string();
    url.query_pairs_mut()
        .append_pair("host", key)
        .append_pair("ts", &timestamp)
        .extend_pairs(params);
    let signature = sign(
        signing_key,
        &HostSignatureRequest {
            method: "GET",
            path,
            query: url.query().unwrap(),
            timestamp: &timestamp,
            body: b"",
        },
    )
    .unwrap();
    url.query_pairs_mut().append_pair("sign", &signature);
    url
}

#[derive(QueryableByName)]
struct Check {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

#[derive(QueryableByName)]
struct TenantEnvelope {
    #[diesel(sql_type = Binary)]
    tenant_key_enc: Vec<u8>,
}

struct EventFixtureSigner(SigningKey);

#[async_trait::async_trait]
impl DeviceSigner for EventFixtureSigner {
    /// Exposes the fixture's public device key.
    fn public_key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// Signs the SDK's device proof using the fixture key.
    async fn sign(&self, message: &[u8]) -> SdkResult<[u8; 64]> {
        Ok(self.0.sign(message).to_bytes())
    }
}

#[derive(QueryableByName)]
struct AnalyticsRow {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Timestamptz)]
    ts: DateTime<Utc>,
    #[diesel(sql_type = Text)]
    event: String,
    #[diesel(sql_type = Jsonb)]
    payload: Value,
}

/// Verifies signed SDK delivery, tenant isolation and atomic, retry-safe ingestion.
#[tokio::test]
async fn events_batch_test() {
    // given
    let initialized = adapter_startup::serving_database("dist_events_process");
    let mut database = reqwest::Url::parse(&initialized).unwrap();
    let admin_url = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
    database.set_username(admin_url.username()).unwrap();
    database.set_password(admin_url.password()).unwrap();
    let mut owner = PgConnection::establish(database.as_str()).unwrap();
    let role = format!("dist_events_{}", Uuid::new_v4().simple());
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let app = Uuid::now_v7();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let org = Uuid::now_v7();
    let other_tenant = Uuid::now_v7();
    let other_org = Uuid::now_v7();
    let other_app = Uuid::now_v7();
    let other_ref = PublicIdKind::MiniApp.encode(other_app.as_u128());
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_dist_app, mp_identity_app TO {role};
         GRANT SELECT ON public.__diesel_schema_migrations TO {role};
         INSERT INTO public.tenants (id,name,domain)
           VALUES ('{tenant}', 'Events', 'events.example'),
                  ('{other_tenant}', 'Other', 'other-events.example');
         INSERT INTO public.users (id,tenant_id,username,email,password_hash)
           VALUES (1,'{tenant}','owner','owner@example.test','fixture'),
                  (2,'{other_tenant}','other','other@example.test','fixture');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
           VALUES ('{host}','{tenant}','event-host','Events',ARRAY['web']);
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id)
           VALUES ('{org}','{tenant}','events-org','Events',1),
                  ('{other_org}','{other_tenant}','other-events-org','Other',2);
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name)
           VALUES ('{app}','{tenant}','{org}','{app_ref}','App'),
                  ('{other_app}','{other_tenant}','{other_org}','{other_ref}','Other');"
        ))
        .unwrap();
    database.set_username(&role).unwrap();
    database.set_password(None).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let kms_key = directory.path().join("kms.key");
    std::fs::write(&kms_key, [0x62; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    let (host_key, sign_key) = seed_host_key(&mut owner, &kms, host).await;
    let (other_key, other_sign_key) = seed_host_key(&mut owner, &kms, host).await;
    let client = reqwest::Client::new();
    let (mut server, origin) = start_server(
        &client,
        directory.path(),
        database.as_str(),
        &[
            ("KMS_BACKEND", "local"),
            ("KMS_LOCAL_KEY_FILE", kms_key.to_str().unwrap()),
            ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
            ("KMS_TENANT_KEY_WRAP_REF", TENANT_WRAP_REF),
            ("HTTP_RATE_LIMIT_MAX_REQUESTS", "1000"),
            (
                "DIST_MANIFEST_RPM_PER_HOST",
                if cfg!(feature = "miniapp-distribution") {
                    "20000"
                } else {
                    "0"
                },
            ),
        ],
    )
    .await;
    let timestamp = Utc::now().to_rfc3339();
    let batch = |count| {
        json!({
            "request_id": Uuid::now_v7(),
            "device": "event-device-fixture", "sdk": "0.1.0", "dimina": "4.0.0", "os": "web",
            "events": (0..count).map(|i| json!({
                "type": "launch", "app_id": app_ref, "version_code": 7, "scene": "1001",
                "locale": "zh-CN", "ts": timestamp, "event_id": format!("launch-{i}")
            })).collect::<Vec<_>>(),
        })
    };
    let send = |batch: &Value| {
        signed(
            &client,
            &origin,
            EVENTS,
            &host_key.host_key,
            &sign_key,
            batch,
        )
    };

    // when
    let accepted = send(&batch(500)).send().await.unwrap();

    // then
    if !cfg!(feature = "miniapp-distribution") {
        assert_eq!(accepted.status().as_u16(), 404);
        assert_eq!(accepted.headers()["ratelimit-limit"], "1000");
        assert_eq!(accepted.json::<Value>().await.unwrap()["code"], 1002);
        let empty = diesel::sql_query(
            "SELECT NOT EXISTS (SELECT 1 FROM mp_dist.sdk_event_inbox)
                AND NOT EXISTS (SELECT 1 FROM mp_analytics.analytics_outbox) AS ok",
        )
        .get_result::<Check>(&mut owner)
        .unwrap();
        assert!(empty.ok);
        server.kill().await.unwrap();
        return;
    }
    let status = accepted.status();
    let body: Value = accepted.json().await.unwrap();
    assert_eq!(status.as_u16(), 200, "{body}");
    assert_eq!(body["data"], json!({"accepted": 500, "dropped": 0}));
    let rejected = send(&batch(501)).send().await.unwrap();
    assert_eq!(rejected.status().as_u16(), 400);
    assert_eq!(rejected.json::<Value>().await.unwrap()["code"], 1001);
    let mut oversized = batch(0);
    oversized["device"] = json!("x".repeat(1024 * 1024));
    let rejected = send(&oversized).send().await.unwrap();
    assert_eq!(rejected.status().as_u16(), 400);
    assert_eq!(rejected.json::<Value>().await.unwrap()["code"], 1001);
    let invalid_signature = signed(
        &client,
        &origin,
        EVENTS,
        &host_key.host_key,
        &[0; 32],
        &batch(0),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(invalid_signature.status().as_u16(), 401);
    assert_eq!(
        invalid_signature.json::<Value>().await.unwrap()["code"],
        mp_server::errors::ErrorCode::SignatureInvalid as i32,
    );

    let mut mixed = batch(7);
    mixed["events"][1]["app_id"] = json!(other_ref);
    mixed["events"][2]["ts"] = json!("2020-01-01T00:00:00Z");
    mixed["events"][3]["type"] = json!("future_event");
    mixed["events"][4]["type"] = json!("update_downloaded");
    mixed["events"][4]["event_id"] = json!("downloaded");
    mixed["events"][5]["type"] = json!("update_failed");
    mixed["events"][5]["event_id"] = json!("failed");
    mixed["events"][5]["reason"] = json!("private-fixture-detail");
    mixed["events"][6]["event_id"] = Value::Null;
    for _ in 0..2 {
        mixed["request_id"] = json!(Uuid::now_v7());
        let response = send(&mixed).send().await.unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(
            response.json::<Value>().await.unwrap()["data"],
            json!({"accepted": 4, "dropped": 3}),
        );
    }

    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: host_key.host_key.clone(),
        host_secret: host_key.secret.clone(),
        base_url: origin.clone(),
        storage_root: directory.path().join("sdk"),
    })
    .device(
        "event-device-fixture",
        "web",
        Arc::new(EventFixtureSigner(SigningKey::from_bytes(&[0x73; 32]))),
    )
    .runtime(tokio::runtime::Handle::current())
    .build()
    .await
    .unwrap();
    let queue = sdk.event_queue(&app_ref).unwrap();
    let event: DistEventsBatchRequestEvents = serde_json::from_value(json!({
        "type": "update_applied", "app_id": app_ref, "version_code": 7,
        "scene": "1001", "locale": "zh-CN", "ts": timestamp, "event_id": "sdk-applied",
    }))
    .unwrap();
    queue.enqueue(vec![event]).await.unwrap();
    assert_eq!(
        sdk.flush_events(&app_ref, "4.0.0", "web").await.unwrap(),
        EventFlush::Delivered {
            accepted: 1,
            dropped: 0
        },
    );
    assert_eq!(queue.pending_count().await.unwrap(), 0);

    owner
        .batch_execute(&format!(
            "ALTER TABLE mp_dist.sdk_event_inbox ADD CONSTRAINT reject_events_fixture
         CHECK (host_app_id <> '{host}') NOT VALID;"
        ))
        .unwrap();
    let mut failing = batch(1);
    failing["events"][0]["event_id"] = json!("must-roll-back");
    let failed = send(&failing).send().await.unwrap();
    assert_eq!(failed.status().as_u16(), 503);
    owner
        .batch_execute("ALTER TABLE mp_dist.sdk_event_inbox DROP CONSTRAINT reject_events_fixture;")
        .unwrap();

    let rows = diesel::sql_query(
        "SELECT id, ts, event, payload FROM mp_analytics.analytics_outbox ORDER BY id",
    )
    .load::<AnalyticsRow>(&mut owner)
    .unwrap();
    assert_eq!(rows.len(), 504);
    assert_eq!(
        rows.iter()
            .filter(|row| row.event == "MiniAppLaunch")
            .count(),
        501
    );
    let mut counts = std::collections::HashMap::new();
    for row in rows {
        assert_eq!(row.payload["app_id"], json!(app));
        assert_eq!(row.payload["host_app_id"], json!(host));
        assert_eq!(row.payload["device_hash"].as_str().unwrap().len(), 64);
        if row.event == "UpdateFailed" {
            assert_eq!(row.payload["reason"], "other");
        }
        *counts.entry(row.event.clone()).or_insert(0) += 1;
        mp_server::analytics::NormalizedAnalyticsEvent::from_outbox_payload(
            row.id,
            tenant,
            row.ts,
            NonZeroU16::new(7).unwrap(),
            &row.event,
            row.payload,
        )
        .unwrap();
    }
    assert_eq!(counts["UpdateApplied"], 1);
    assert_eq!(counts["UpdateDownloaded"], 1);
    assert_eq!(counts["UpdateFailed"], 1);
    assert!(
        diesel::sql_query(
            "SELECT count(*) = 4 AND bool_and(
           tenant_id = $1 AND host_app_id = $2 AND received_at = processed_at
           AND length(batch->>'device') = 64
         ) AS ok FROM mp_dist.sdk_event_inbox"
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(host)
        .get_result::<Check>(&mut owner)
        .unwrap()
        .ok
    );

    let remaining: usize = failed.headers()["ratelimit-remaining"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(failed.headers()["ratelimit-limit"], "120");
    for _ in 0..remaining {
        assert_eq!(send(&batch(0)).send().await.unwrap().status().as_u16(), 200);
    }
    let limited = send(&batch(0)).send().await.unwrap();
    assert_eq!(limited.status().as_u16(), 429);
    assert!(limited.headers().contains_key("retry-after"));
    assert_eq!(limited.json::<Value>().await.unwrap()["code"], 1005);
    let distinct_key = signed(
        &client,
        &origin,
        EVENTS,
        &other_key.host_key,
        &other_sign_key,
        &batch(0),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(distinct_key.status().as_u16(), 200);
    server.kill().await.unwrap();
}

/// Constructs a signed request over the exact JSON bytes sent by the host.
fn signed(
    client: &reqwest::Client,
    origin: &str,
    path: &str,
    host_key: &str,
    signing_key: &[u8; 32],
    body: &Value,
) -> reqwest::RequestBuilder {
    signed_at(
        client,
        origin,
        path,
        host_key,
        signing_key,
        body,
        Utc::now().timestamp(),
    )
}

/// Selects a distinct valid host timestamp for retries that target the same challenge.
fn signed_at(
    client: &reqwest::Client,
    origin: &str,
    path: &str,
    host_key: &str,
    signing_key: &[u8; 32],
    body: &Value,
    at: i64,
) -> reqwest::RequestBuilder {
    let body = serde_json::to_vec_pretty(body).unwrap();
    let ts = at.to_string();
    let mac = sign(
        signing_key,
        &HostSignatureRequest {
            method: "POST",
            path,
            query: "",
            timestamp: &ts,
            body: &body,
        },
    )
    .unwrap();
    client
        .post(format!("{origin}{path}"))
        .header("X-Host-Key", host_key)
        .header("X-Host-Ts", ts)
        .header("X-Host-Sign", mac)
        .header("X-Tenant-Id", Uuid::nil().to_string())
        .header("Content-Type", "application/json")
        .body(body)
}

/// Creates an isolated signing credential under the configured envelope reference.
async fn seed_host_key(
    owner: &mut PgConnection,
    kms: &LocalKmsEnvelope,
    host: Uuid,
) -> (GeneratedHostKey, zeroize::Zeroizing<[u8; 32]>) {
    let credential = GeneratedHostKey::generate().unwrap();
    let signing_key =
        mp_kernel::host_key::derive_sign_key(&credential.host_key, &credential.secret);
    let wrapped = kms
        .wrap(HOST_WRAP_REF, signing_key.as_slice())
        .await
        .unwrap();
    diesel::sql_query(
        "INSERT INTO mp_identity.host_app_key (host_app_id,host_key,secret_hash,sign_key_enc)
           VALUES ($1,$2,'fixture',$3)",
    )
    .bind::<SqlUuid, _>(host)
    .bind::<Text, _>(&credential.host_key)
    .bind::<Binary, _>(&wrapped)
    .execute(owner)
    .unwrap();
    (credential, signing_key)
}

/// Starts a restricted server process and waits until its HTTP listener is ready.
async fn start_server(
    client: &reqwest::Client,
    directory: &Path,
    database: &str,
    settings: &[(&str, &str)],
) -> (tokio::process::Child, String) {
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut server = adapter_startup::spawn_server(directory, database, port, settings);
    let origin = format!("http://127.0.0.1:{port}");
    let live = format!("{origin}/api/v1/health/live");
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            assert!(
                server.try_wait().unwrap().is_none(),
                "server exited during startup: {}",
                std::fs::read_to_string(directory.join("stderr.log")).unwrap()
            );
            if client
                .get(&live)
                .send()
                .await
                .is_ok_and(|response| response.status().is_success())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("start the real serving process");
    (server, origin)
}

/// The distribution feature controls signed rotation of an existing device's manifest token.
#[tokio::test]
async fn should_expose_signed_manifest_rotation_only_with_distribution() {
    use ed25519_dalek::{Signer, SigningKey};
    use mp_kernel::ids::{OpaqueToken, TokenPrefix};
    use mp_server::repository::diesel_impl::manifest_token::ManifestTokenRepository;
    use mp_server::repository::diesel_impl::manifest_token::ManifestTokenStatus;

    let initialized = adapter_startup::serving_database("manifest_rotation_process");
    let mut database = reqwest::Url::parse(&initialized).unwrap();
    let admin_url = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
    database.set_username(admin_url.username()).unwrap();
    database.set_password(admin_url.password()).unwrap();
    let mut owner = PgConnection::establish(database.as_str()).unwrap();
    let role = format!("manifest_rotation_{}", Uuid::new_v4().simple());
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let device_ref = PublicIdKind::DeviceKey.encode(device.as_u128());
    let device_signer = SigningKey::from_bytes(&[0x47; 32]);
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_dist_app, mp_identity_app TO {role};
         GRANT SELECT ON public.__diesel_schema_migrations TO {role};
         INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant}', 'Rotation', 'rotation.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
           VALUES ('{host}','{tenant}','manifest-rotation','Rotation',ARRAY['web']);"
    )).unwrap();
    diesel::sql_query(
        "INSERT INTO mp_auth.device_key (tenant_id, host_app_id, id, device_hash, public_key)
             VALUES ($1,$2,$3,$4,$5)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(host)
    .bind::<SqlUuid, _>(device)
    .bind::<Binary, _>([0x76; 32].as_slice())
    .bind::<Binary, _>(device_signer.verifying_key().as_bytes())
    .execute(&mut owner)
    .unwrap();
    let original = ManifestTokenRepository::issue(
        &mut owner,
        tenant,
        host,
        device,
        Utc::now() - chrono::Duration::days(26),
    )
    .unwrap();
    database.set_username(&role).unwrap();
    database.set_password(None).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let kms_key = directory.path().join("kms.key");
    std::fs::write(&kms_key, [0x53; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    let (host_key, sign_key) = seed_host_key(&mut owner, &kms, host).await;
    let client = reqwest::Client::new();
    let settings = [
        ("KMS_BACKEND", "local"),
        ("KMS_LOCAL_KEY_FILE", kms_key.to_str().unwrap()),
        ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
        ("MANIFEST_TOKEN_TTL_DAYS", "11"),
        ("MANIFEST_TOKEN_OVERLAP_DAYS", "5"),
    ];
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    let namespace = format!("mp:rotate-cache:{}:", Uuid::new_v4());
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    let settings = {
        let mut settings = settings.to_vec();
        settings.extend([
            ("CACHE_BACKEND", "redis"),
            ("REDIS_URL", redis_url.as_str()),
            ("REDIS_KEY_PREFIX", namespace.as_str()),
        ]);
        settings
    };
    let (mut server, origin) =
        start_server(&client, directory.path(), database.as_str(), &settings).await;

    let timestamp = Utc::now().timestamp();
    let send = |offset: i64, elapsed: i64, signer: &SigningKey| {
        let device_ts = timestamp + elapsed;
        let proof = format!("mp-mt-rotate\n{device_ref}\n{device_ts}");
        let signature = URL_SAFE_NO_PAD.encode(signer.sign(proof.as_bytes()).to_bytes());
        signed_at(
            &client,
            &origin,
            ROTATE,
            &host_key.host_key,
            &sign_key,
            &json!({"device_key_ref": device_ref}),
            timestamp + offset,
        )
        .header("X-Device-Ts", device_ts.to_string())
        .header("X-Device-Sign", signature)
    };
    let first = send(0, 0, &device_signer).send().await.unwrap();
    if !cfg!(feature = "miniapp-distribution") {
        assert_eq!(first.status().as_u16(), 404);
        let response: Value = first.json().await.unwrap();
        assert_eq!(response["code"], 1002);
        let untouched = diesel::sql_query(
            "SELECT count(*) = 1 AND bool_and(expires_at = $2 AND revoked_at IS NULL) AS ok
             FROM mp_dist.manifest_token WHERE device_key_id = $1",
        )
        .bind::<SqlUuid, _>(device)
        .bind::<Timestamptz, _>(original.expires_at)
        .get_result::<Check>(&mut owner)
        .unwrap();
        assert!(untouched.ok);
        server.kill().await.unwrap();
        return;
    }
    assert_eq!(first.status().as_u16(), 200);
    assert_eq!(first.headers()["Cache-Control"], "no-store");
    let first: Value = first.json().await.unwrap();
    let first_digest = OpaqueToken::presented_hash(
        TokenPrefix::Manifest,
        first["data"]["manifest_token"].as_str().unwrap(),
    )
    .unwrap();
    let expiry =
        chrono::DateTime::parse_from_rfc3339(first["data"]["expires_at"].as_str().unwrap())
            .unwrap();
    let configured = diesel::sql_query(
        "SELECT (expires_at = created_at + interval '264 hours'
                 AND date_trunc('milliseconds', expires_at) = $2) AS ok
           FROM mp_dist.manifest_token WHERE token_hash = $1",
    )
    .bind::<Binary, _>(first_digest.as_slice())
    .bind::<Timestamptz, _>(expiry.to_utc())
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(
        configured.ok,
        "rotation must persist the configured 11-day expiry"
    );
    let clock = Utc::now();
    let status = |conn: &mut PgConnection, digest| {
        ManifestTokenRepository::lookup(conn, &digest, clock).unwrap()
    };
    assert!(
        matches!(status(&mut owner, original.token.hash()), ManifestTokenStatus::Active(binding) if binding.expires_at == original.expires_at)
    );

    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    let (mut redis, old_addresses, other_address) = {
        use mp_infra::cache::{CacheClient, CacheKeyspace};

        let cache = CacheClient::open(
            &redis_url,
            CacheKeyspace::new("test", Some(&namespace)).unwrap(),
        )
        .unwrap();
        let mut connection = cache.connect().await.unwrap();
        let mut addresses = Vec::new();
        for digest in [original.token.hash(), first_digest] {
            let ManifestTokenStatus::Active(binding) = status(&mut owner, digest) else {
                panic!("expected a valid prior manifest binding");
            };
            let address = format!("mp:mt:{}", hex::encode(digest));
            connection
                .set(&address, &serde_json::to_vec(&binding).unwrap(), Some(60))
                .await
                .unwrap();
            addresses.push(address);
        }
        let other_address = format!("mp:mt:{}", hex::encode([0x7; 32]));
        connection
            .set(&other_address, b"other", Some(60))
            .await
            .unwrap();
        (connection, addresses, other_address)
    };

    for (offset, elapsed, signer) in [
        (1, -600, &device_signer),
        (2, 2, &SigningKey::from_bytes(&[0x48; 32])),
    ] {
        let invalid = send(offset, elapsed, signer).send().await.unwrap();
        assert_eq!(invalid.status().as_u16(), 401);
        let invalid: Value = invalid.json().await.unwrap();
        assert_eq!(invalid["code"], 3401);
    }
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    {
        owner
            .batch_execute(&format!(
                "ALTER TABLE mp_dist.manifest_token ADD CONSTRAINT reject_rotation_cache_fixture
             CHECK (host_app_id <> '{host}') NOT VALID",
            ))
            .unwrap();
        let failing_rotation = send(6, 6, &device_signer).send().await.unwrap();
        assert_eq!(failing_rotation.status().as_u16(), 503);
        owner
            .batch_execute(
                "ALTER TABLE mp_dist.manifest_token DROP CONSTRAINT reject_rotation_cache_fixture",
            )
            .unwrap();
        for address in &old_addresses {
            assert!(redis
                .get::<Option<Vec<u8>>>(address)
                .await
                .unwrap()
                .is_some());
        }
    }
    let second = send(3, 3, &device_signer).send().await.unwrap();
    assert_eq!(second.status().as_u16(), 200);
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    {
        for address in &old_addresses {
            assert_eq!(
                redis.get::<Option<Vec<u8>>>(address).await.unwrap(),
                None,
                "a committed rotation must evict the preceding bindings",
            );
        }
        assert_eq!(
            redis
                .get::<Option<String>>(&other_address)
                .await
                .unwrap()
                .as_deref(),
            Some("other"),
        );
    }
    let second: Value = second.json().await.unwrap();
    let second_digest = OpaqueToken::presented_hash(
        TokenPrefix::Manifest,
        second["data"]["manifest_token"].as_str().unwrap(),
    )
    .unwrap();
    assert!(matches!(
        status(&mut owner, original.token.hash()),
        ManifestTokenStatus::Revoked
    ));
    assert!(matches!(
        status(&mut owner, first_digest),
        ManifestTokenStatus::Active(_)
    ));
    let overlap = diesel::sql_query(
        "SELECT (prior.expires_at = next.created_at + interval '120 hours') AS ok
           FROM mp_dist.manifest_token prior, mp_dist.manifest_token next
          WHERE prior.token_hash = $1 AND next.token_hash = $2",
    )
    .bind::<Binary, _>(first_digest.as_slice())
    .bind::<Binary, _>(second_digest.as_slice())
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(overlap.ok, "the previous token must have a 5-day overlap");
    assert!(matches!(
        status(&mut owner, second_digest),
        ManifestTokenStatus::Active(_)
    ));
    let replacement = SigningKey::from_bytes(&[0x49; 32]);
    diesel::sql_query("UPDATE mp_auth.device_key SET public_key = $1 WHERE id = $2")
        .bind::<Binary, _>(replacement.verifying_key().as_bytes())
        .bind::<SqlUuid, _>(device)
        .execute(&mut owner)
        .unwrap();
    let replaced = send(4, 4, &device_signer).send().await.unwrap();
    assert_eq!(replaced.status().as_u16(), 401);
    let replaced: Value = replaced.json().await.unwrap();
    assert_eq!(replaced["code"], 3401);
    assert!(matches!(
        status(&mut owner, first_digest),
        ManifestTokenStatus::Active(_)
    ));
    assert_eq!(
        send(5, 5, &replacement)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    server.kill().await.unwrap();
}

/// Issues a signed host token and verifies the public error for an invalid user identifier.
async fn check_host_session_endpoint(
    client: &reqwest::Client,
    origin: &str,
    host_key: &str,
    signing_key: &[u8; 32],
    owner: &mut PgConnection,
    scope: DeviceScope,
) {
    let send = |body: &Value| signed(client, origin, HOST_SESSION, host_key, signing_key, body);
    let invalid = send(&json!({"host_user_id": "界".repeat(129)}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status().as_u16(), 400);
    let invalid: Value = invalid.json().await.unwrap();
    assert_eq!(invalid["code"], 1001);
    assert!(invalid["details"]["fields"]
        .to_string()
        .contains("host_user_id"));
    let issued = send(&json!({
        "host_user_id": "external-host-user",
        "profile": {"nickname": "Fixture User", "avatar_url": "https://avatar.example.test/image.png",
                    "phone": "+8619900000001"},
    })).send().await.unwrap();
    assert_eq!(issued.status().as_u16(), 200);
    assert_eq!(issued.headers()["Cache-Control"], "no-store");
    let issued: Value = issued.json().await.unwrap();
    assert_eq!(issued["code"], 0);
    assert!(issued["data"]["host_user_token"]
        .as_str()
        .unwrap()
        .starts_with("mphu_"));
    let expiry =
        chrono::DateTime::parse_from_rfc3339(issued["data"]["expires_at"].as_str().unwrap())
            .unwrap();
    assert!((604_795..=604_800).contains(&(expiry.with_timezone(&Utc) - Utc::now()).num_seconds()));

    let updated = send(&json!({
        "host_user_id": "external-host-user",
        "profile": {"nickname": "Updated User", "avatar_url": "https://avatar.example.test/image.png"},
        "ttl": 60 * 86_400,
    }))
    .send()
    .await
    .unwrap();
    assert_eq!(updated.status().as_u16(), 200);
    let updated: Value = updated.json().await.unwrap();
    let expiry =
        chrono::DateTime::parse_from_rfc3339(updated["data"]["expires_at"].as_str().unwrap())
            .unwrap();
    assert!(
        (2_591_995..=2_592_000).contains(&(expiry.with_timezone(&Utc) - Utc::now()).num_seconds())
    );
    let durable = diesel::sql_query(
        "SELECT count(DISTINCT u.id) = 1 AND count(s.id) = 2
              AND bool_and(u.nickname = 'Updated User' AND u.phone_e164 IS NULL) AS ok
         FROM mp_auth.mp_user u JOIN mp_dist.host_session s ON s.user_id = u.id
         WHERE u.tenant_id = $1 AND u.host_app_id = $2 AND u.host_user_id = 'external-host-user'",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .get_result::<Check>(owner)
    .unwrap();
    assert!(durable.ok);
    diesel::sql_query(
        "UPDATE mp_auth.mp_user SET state = 'banned'
         WHERE tenant_id = $1 AND host_app_id = $2 AND host_user_id = 'external-host-user'",
    )
    .bind::<SqlUuid, _>(scope.tenant_id)
    .bind::<SqlUuid, _>(scope.host_app_id)
    .execute(owner)
    .unwrap();
    let banned = send(&json!({"host_user_id": "external-host-user"}))
        .send()
        .await
        .unwrap();
    assert_eq!(banned.status().as_u16(), 403);
    let banned: Value = banned.json().await.unwrap();
    assert_eq!(banned["code"], 1200);
}

/// The served route validates raw signatures and input, then persists the tenant-keyed device.
#[tokio::test]
async fn should_be_idempotent_when_same_public_key() {
    let initialized = adapter_startup::serving_database("device_registration_process");
    let mut database = reqwest::Url::parse(&initialized).unwrap();
    let admin_url = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
    database.set_username(admin_url.username()).unwrap();
    database.set_password(admin_url.password()).unwrap();
    let mut owner = PgConnection::establish(database.as_str()).unwrap();
    let role = format!("device_registration_{}", Uuid::new_v4().simple());
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_auth_app, mp_dist_app, mp_identity_app TO {role};
             GRANT SELECT ON public.__diesel_schema_migrations TO {role};
             INSERT INTO public.tenants (id,name,domain,tenant_ref)
               VALUES ('{tenant}','Register','signed-device-registration.example','mp_tnt_devicefixture');
             INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
               VALUES ('{host}','{tenant}','signed-register-host','Register',ARRAY['web']);"
        ))
        .unwrap();
    database.set_username(&role).unwrap();
    database.set_password(None).unwrap();

    let directory = tempfile::tempdir().unwrap();
    let kms_key = directory.path().join("kms.key");
    std::fs::write(&kms_key, [0x53; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    let (credential, signing_key) = seed_host_key(&mut owner, &kms, host).await;
    #[cfg(feature = "redis-cache")]
    let (other_credential, other_signing_key) = {
        let other_host = Uuid::now_v7();
        owner
            .batch_execute(&format!(
                "INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms,user_source)
                   VALUES ('{other_host}','{tenant}','other-register-host','Other',ARRAY['web'],'native');"
            ))
            .unwrap();
        seed_host_key(&mut owner, &kms, other_host).await
    };
    let settings = [
        ("MP_ROLE", "api,auth"),
        ("KMS_BACKEND", "local"),
        ("KMS_LOCAL_KEY_FILE", kms_key.to_str().unwrap()),
        ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
        ("KMS_TENANT_KEY_WRAP_REF", TENANT_WRAP_REF),
        ("PLATFORM_AUTH_BASE_DOMAIN", "example.test"),
        ("MANIFEST_TOKEN_TTL_DAYS", "12"),
        ("APP__DIST__MANIFEST_TOKEN_TTL_DAYS", "9"),
    ];
    #[cfg(feature = "redis-cache")]
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    #[cfg(feature = "redis-cache")]
    let namespace = format!("mp:register:{}:", Uuid::new_v4());
    #[cfg(feature = "redis-cache")]
    let settings = {
        let mut settings = settings.to_vec();
        settings.extend([
            ("CACHE_BACKEND", "redis"),
            ("REDIS_URL", redis_url.as_str()),
            ("REDIS_KEY_PREFIX", namespace.as_str()),
        ]);
        settings
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let (_server, origin) =
        start_server(&client, directory.path(), database.as_str(), &settings).await;

    check_host_session_endpoint(
        &client,
        &origin,
        &credential.host_key,
        &signing_key,
        &mut owner,
        DeviceScope {
            tenant_id: tenant,
            host_app_id: host,
        },
    )
    .await;
    #[cfg(feature = "redis-cache")]
    {
        let native = signed(
            &client,
            &origin,
            HOST_SESSION,
            &other_credential.host_key,
            &other_signing_key,
            &json!({"host_user_id": "source-native"}),
        )
        .send()
        .await
        .unwrap();
        assert_eq!(native.status().as_u16(), 403);
        let native: Value = native.json().await.unwrap();
        assert_eq!(native["code"], 1103);
        assert_eq!(native["details"]["reason"], "user_source_native");
    }

    let send = |body: &Value| {
        signed(
            &client,
            &origin,
            PATH,
            &credential.host_key,
            &signing_key,
            body,
        )
    };
    let mut body = json!({
        "device": "fixture-native-device",
        "platform": "web",
        "public_key": URL_SAFE_NO_PAD.encode([0x41; 31]),
        "sdk": "1.0"
    });
    let bad_request = send(&body);
    #[cfg(feature = "redis-cache")]
    let replay = bad_request.try_clone().unwrap();
    let bad = bad_request.send().await.unwrap();
    assert_eq!(bad.status().as_u16(), 400);
    let bad: Value = bad.json().await.unwrap();
    assert_eq!(bad["code"], 1001);
    assert!(bad["details"]["fields"].to_string().contains("public_key"));
    #[cfg(feature = "redis-cache")]
    {
        let replay = replay.send().await.unwrap();
        assert_eq!(replay.status().as_u16(), 401);
        let replay: Value = replay.json().await.unwrap();
        assert_eq!(replay["code"], 3401);
        assert_eq!(replay["details"]["reason"], "replay");
    }

    let tampered = send(&body)
        .body("not the signed bytes")
        .send()
        .await
        .unwrap();
    assert_eq!(tampered.status().as_u16(), 401);
    let tampered: Value = tampered.json().await.unwrap();
    assert_eq!(tampered["code"], 3401);

    let device_signer = ed25519_dalek::SigningKey::from_bytes(&[0x46; 32]);
    let public_key = device_signer.verifying_key().to_bytes();
    body["public_key"] = json!(URL_SAFE_NO_PAD.encode(public_key));
    body["platform"] = json!("unknown");
    let bad_platform = send(&body).send().await.unwrap();
    assert_eq!(bad_platform.status().as_u16(), 400);
    let bad_platform: Value = bad_platform.json().await.unwrap();
    assert_eq!(bad_platform["code"], 1001);
    assert!(bad_platform["details"]["fields"]
        .to_string()
        .contains("platform"));

    let before = diesel::sql_query(
        "SELECT (SELECT count(*) FROM mp_auth.device_key) = 0
          AND NOT EXISTS (SELECT 1 FROM public.tenants WHERE tenant_key_enc IS NOT NULL) AS ok",
    )
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(before.ok);

    body["platform"] = json!("web");
    let first = send(&body).send().await.unwrap();
    assert_eq!(first.status().as_u16(), 200);
    assert_eq!(first.headers()["Cache-Control"], "no-store");
    let first: Value = first.json().await.unwrap();
    assert_eq!(first["code"], 0);
    let id = first["data"]["device_key_ref"].as_str().unwrap();
    assert!(id.starts_with("mp_dk_"));
    assert!(first["data"]["manifest_token"]
        .as_str()
        .unwrap()
        .starts_with("mpmt_"));
    assert!(chrono::DateTime::parse_from_rfc3339(
        first["data"]["manifest_token_expires_at"].as_str().unwrap()
    )
    .is_ok());
    let device = Uuid::from_u128(PublicIdKind::DeviceKey.decode(id).unwrap());
    let expiry =
        DateTime::parse_from_rfc3339(first["data"]["manifest_token_expires_at"].as_str().unwrap())
            .unwrap();
    let duration = diesel::sql_query(
        "SELECT (expires_at = created_at + interval '216 hours'
                 AND date_trunc('milliseconds', expires_at) = $2) AS ok
           FROM mp_dist.manifest_token WHERE device_key_id = $1",
    )
    .bind::<SqlUuid, _>(device)
    .bind::<Timestamptz, _>(expiry.to_utc())
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(
        duration.ok,
        "registration must persist the configured 9-day expiry"
    );
    #[cfg(feature = "redis-cache")]
    {
        use mp_infra::{
            cache::{CacheClient, CacheKeyspace},
            redis_state::RedisStateClient,
        };

        const CHALLENGE: &str = "/oauth2/device:challenge";
        let auth_role = format!("device_challenge_{}", Uuid::new_v4().simple());
        owner.batch_execute(&format!(
            "CREATE ROLE {auth_role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD 'local_challenge_fixture';
             GRANT mp_auth_app, mp_identity_app TO {auth_role};
             GRANT SELECT ON public.__diesel_schema_migrations TO {auth_role};"
        )).unwrap();
        let mut auth_url = database.clone();
        auth_url.set_username(&auth_role).unwrap();
        auth_url
            .set_password(Some("local_challenge_fixture"))
            .unwrap();
        let auth_directory = tempfile::tempdir().unwrap();
        let mut auth_settings: Vec<_> = settings
            .iter()
            .copied()
            .filter(|(name, _)| !matches!(*name, "MP_ROLE" | "KMS_TENANT_KEY_WRAP_REF"))
            .collect();
        auth_settings.push(("MP_ROLE", "auth"));
        let (_auth, auth_origin) = start_server(
            &client,
            auth_directory.path(),
            auth_url.as_str(),
            &auth_settings,
        )
        .await;
        let input = json!({"device_key_ref": id});
        let other = signed(
            &client,
            &auth_origin,
            CHALLENGE,
            &other_credential.host_key,
            &other_signing_key,
            &input,
        )
        .send()
        .await
        .unwrap();
        assert_eq!(other.status().as_u16(), 401);
        let other: Value = other.json().await.unwrap();
        assert_eq!(other["code"], 3400);
        assert_eq!(other["details"]["reason"], "device_unknown");

        let challenge = signed(
            &client,
            &auth_origin,
            CHALLENGE,
            &credential.host_key,
            &signing_key,
            &input,
        )
        .send()
        .await
        .unwrap();
        assert_eq!(challenge.status().as_u16(), 200);
        assert_eq!(challenge.headers()["Cache-Control"], "no-store");
        let challenge: Value = challenge.json().await.unwrap();
        assert_eq!(challenge["data"]["expires_in"], 60);
        let value = challenge["data"]["challenge"].as_str().unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(value).unwrap().len(), 32);
        let mut raw = RedisStateClient::open(&redis_url)
            .unwrap()
            .connect()
            .unwrap();
        let ttl = raw.ttl(&format!("{namespace}devch:{value}")).unwrap();
        assert!((55..=60).contains(&ttl));
        let mut cache = CacheClient::open(
            &redis_url,
            CacheKeyspace::new("test", Some(&namespace)).unwrap(),
        )
        .unwrap()
        .connect()
        .await
        .unwrap();
        let stored: String = cache.get(&format!("mp:devch:{value}")).await.unwrap();
        assert_eq!(stored, device.to_string());

        use ed25519_dalek::Signer;

        const SESSION: &str = "/oauth2/device:session";
        const ISSUER_HOST: &str = "auth.mp_tnt_devicefixture.example.test";
        let request_ts = Utc::now().timestamp();
        let issuer = format!("https://{ISSUER_HOST}");
        let sign_proof = |challenge: &str| {
            let mut proof = URL_SAFE_NO_PAD.decode(challenge).unwrap();
            proof.extend_from_slice(issuer.as_bytes());
            URL_SAFE_NO_PAD.encode(device_signer.sign(&proof).to_bytes())
        };
        let session = |challenge, signature: &str, offset| {
            signed_at(
                &client,
                &auth_origin,
                SESSION,
                &credential.host_key,
                &signing_key,
                &json!({
                    "device_key_ref": id, "challenge": challenge, "signature": signature,
                    "host_key_environment": "sandbox",
                }),
                request_ts + offset,
            )
            .header("Host", ISSUER_HOST)
        };
        let invalid = session(value, &URL_SAFE_NO_PAD.encode([0_u8; 64]), 1)
            .send()
            .await
            .unwrap();
        assert_eq!(invalid.status().as_u16(), 400);
        let invalid: Value = invalid.json().await.unwrap();
        assert_eq!(invalid["code"], 3411);
        assert_eq!(invalid["details"]["reason"], "signature_invalid");
        let signature = sign_proof(value);
        let (left, right) = tokio::join!(
            session(value, &signature, 2).send(),
            session(value, &signature, 3).send()
        );
        let (left, right) = (left.unwrap(), right.unwrap());
        let (valid, duplicate) = if left.status().is_success() {
            (left, right)
        } else {
            (right, left)
        };
        assert_eq!(duplicate.status().as_u16(), 400);
        let duplicate: Value = duplicate.json().await.unwrap();
        assert_eq!(duplicate["code"], 3411);
        assert_eq!(duplicate["details"]["reason"], "challenge_invalid");
        assert_eq!(valid.status().as_u16(), 200);
        let valid: Value = valid.json().await.unwrap();
        assert_eq!(valid["data"]["expires_in"], 86_400);
        let token = valid["data"]["device_session"].as_str().unwrap();
        use mp_kernel::ids::{OpaqueToken, TokenPrefix};
        let digest = OpaqueToken::presented_hash(TokenPrefix::DeviceSession, token).unwrap();
        let signer_environment = diesel::sql_query(
            "SELECT host_key_environment = 'production' AS ok
             FROM mp_auth.device_session WHERE token_hash = $1",
        )
        .bind::<Binary, _>(digest.as_slice())
        .get_result::<Check>(&mut owner)
        .unwrap();
        assert!(signer_environment.ok);
        assert!(valid["data"].get("host_key_environment").is_none());
        assert!(valid["data"].get("user_ref").is_none());
        assert_eq!(raw.ttl(&format!("{namespace}devch:{value}")).unwrap(), -2);
        let reuse = session(value, &signature, 6).send().await.unwrap();
        assert_eq!(reuse.status().as_u16(), 400);
        let reuse: Value = reuse.json().await.unwrap();
        assert_eq!(reuse["code"], 3411);
        assert_eq!(reuse["details"]["reason"], "challenge_invalid");

        let expired: Value = signed_at(
            &client,
            &auth_origin,
            CHALLENGE,
            &credential.host_key,
            &signing_key,
            &input,
            request_ts + 4,
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let expired = expired["data"]["challenge"].as_str().unwrap();
        assert!(raw
            .set_expiry(&format!("{namespace}devch:{expired}"), 0)
            .unwrap());
        let expired = session(expired, &sign_proof(expired), 5)
            .send()
            .await
            .unwrap();
        assert_eq!(expired.status().as_u16(), 400);
        let expired: Value = expired.json().await.unwrap();
        assert_eq!(expired["code"], 3411);
        assert_eq!(expired["details"]["reason"], "challenge_invalid");

        let host_token: Value = signed(
            &client,
            &origin,
            HOST_SESSION,
            &credential.host_key,
            &signing_key,
            &json!({"host_user_id": "device-binding-user"}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let host_token = host_token["data"]["host_user_token"].as_str().unwrap();
        let challenge_for = |device_ref: &str, offset| {
            signed_at(
                &client,
                &auth_origin,
                CHALLENGE,
                &credential.host_key,
                &signing_key,
                &json!({"device_key_ref": device_ref}),
                request_ts + offset,
            )
        };
        let redeem = |device_ref: &str, challenge: &str, host_token: Option<&str>, offset| {
            signed_at(
                &client,
                &auth_origin,
                SESSION,
                &credential.host_key,
                &signing_key,
                &json!({"device_key_ref": device_ref, "challenge": challenge,
                    "signature": sign_proof(challenge), "host_user_token": host_token}),
                request_ts + offset,
            )
            .header("Host", ISSUER_HOST)
        };
        let first_binding: Value = challenge_for(id, 10)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let first_binding = first_binding["data"]["challenge"].as_str().unwrap();
        let bound = redeem(id, first_binding, Some(host_token), 11)
            .send()
            .await
            .unwrap();
        let bound_status = bound.status().as_u16();
        let bound: Value = bound.json().await.unwrap();
        assert_eq!(bound_status, 200, "{bound}");
        let bound_user_ref = bound["data"]["user_ref"].as_str().unwrap();
        let mapped_user = Uuid::from_u128(PublicIdKind::EndUser.decode(bound_user_ref).unwrap());
        assert!(!bound.to_string().contains(&mapped_user.to_string()));
        let bound_session = bound["data"]["device_session"].as_str().unwrap();
        let checked: Value = client
            .get(format!("{auth_origin}/oauth2/session"))
            .header("Authorization", format!("Device {bound_session}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(checked["data"]["user_ref"], bound_user_ref);
        let current_binding = diesel::sql_query(
            "SELECT count(*) = 1 AS ok FROM mp_auth.device_key d
             JOIN mp_dist.host_session h ON h.id = d.bound_host_session_id AND h.user_id = d.user_id
             JOIN mp_auth.device_session s ON s.device_key_id = d.id AND s.host_session_id = h.id
             WHERE d.tenant_id = $1 AND d.host_app_id = $2 AND d.id = $3 AND d.user_id = $4",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(host)
        .bind::<SqlUuid, _>(device)
        .bind::<SqlUuid, _>(mapped_user)
        .get_result::<Check>(&mut owner)
        .unwrap();
        assert!(current_binding.ok);

        let bad_binding: Value = challenge_for(id, 12)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let bad_binding = bad_binding["data"]["challenge"].as_str().unwrap();
        let bad_host_token = format!("mphu_{}", URL_SAFE_NO_PAD.encode([0x18; 32]));
        let rejected = redeem(id, bad_binding, Some(&bad_host_token), 13)
            .send()
            .await
            .unwrap();
        assert_eq!(rejected.status().as_u16(), 401);
        let rejected: Value = rejected.json().await.unwrap();
        assert_eq!(rejected["code"], 3414);

        owner.batch_execute(&format!(
            "INSERT INTO mp_auth.device_key(tenant_id,host_app_id,user_id,device_hash,public_key)
             SELECT '{tenant}', '{host}', '{mapped_user}', decode(repeat(lpad(to_hex(n),2,'0'),32),'hex'),
                    decode(repeat('12',32),'hex') FROM generate_series(1,9) AS n;"
        )).unwrap();
        let quota_candidate: Value = send(&json!({
            "device": "quota-candidate", "platform": "web", "sdk": "1.0",
            "public_key": URL_SAFE_NO_PAD.encode(public_key),
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let quota_candidate = quota_candidate["data"]["device_key_ref"].as_str().unwrap();
        let quota_proof: Value = challenge_for(quota_candidate, 14)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let quota_proof = quota_proof["data"]["challenge"].as_str().unwrap();
        let quota: Value = redeem(quota_candidate, quota_proof, Some(host_token), 15)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(quota["code"], 1206);
        let unbound = diesel::sql_query(
            "SELECT user_id IS NULL AND bound_host_session_id IS NULL AS ok
                                        FROM mp_auth.device_key WHERE id = $1",
        )
        .bind::<SqlUuid, _>(Uuid::from_u128(
            PublicIdKind::DeviceKey.decode(quota_candidate).unwrap(),
        ))
        .get_result::<Check>(&mut owner)
        .unwrap();
        assert!(unbound.ok);

        for (offset, token) in [(16, Some(host_token)), (18, None)] {
            let renewed: Value = challenge_for(id, offset)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let renewed = renewed["data"]["challenge"].as_str().unwrap();
            let renewed: Value = redeem(id, renewed, token, offset + 1)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(renewed["data"]["user_ref"], bound_user_ref);
        }

        let family = Uuid::now_v7();
        let consent_target = Uuid::now_v7();
        owner.batch_execute(&format!(
            "INSERT INTO mp_auth.consent (tenant_id,user_id,miniapp_id,scopes)
               VALUES ('{tenant}','{mapped_user}','{consent_target}',ARRAY['openid']);
             INSERT INTO mp_auth.refresh_family
                 (id,tenant_id,user_id,client_id,device_key_id,absolute_expires_at)
               VALUES ('{family}','{tenant}','{mapped_user}','client','{device}',now()+interval '1 day');
             INSERT INTO mp_auth.access_token
                 (token_hash,tenant_id,kind,user_id,client_id,scopes,refresh_family_id,expires_at)
               VALUES (decode(repeat('86',32),'hex'),'{tenant}','user','{mapped_user}',
                       'client',ARRAY['im.session'],'{family}',now()+interval '15 minutes'),
                      (decode(repeat('87',32),'hex'),'{tenant}','user','{mapped_user}',
                       'client',ARRAY['im.session'],NULL,now()+interval '15 minutes');"
        )).unwrap();
        let access_addresses =
            ["86", "87"].map(|byte| format!("{namespace}at:{}", byte.repeat(32)));
        for address in &access_addresses {
            raw.set_bytes(address, b"credential binding").unwrap();
            raw.set_expiry(address, 60).unwrap();
        }
        let revoke = |offset| {
            signed_at(
                &client,
                &origin,
                "/v1/dist/host-sessions:revoke",
                &credential.host_key,
                &signing_key,
                &json!({"host_user_id": "device-binding-user"}),
                request_ts + offset,
            )
        };
        let bound_digest =
            OpaqueToken::presented_hash(TokenPrefix::DeviceSession, bound_session).unwrap();
        let bound_address = format!("{namespace}dv:{}", hex::encode(bound_digest));
        let anonymous_address = format!("{namespace}dv:{}", hex::encode(digest));
        assert!(raw.exists(&bound_address).unwrap());
        let anonymous = client
            .get(format!("{auth_origin}/oauth2/session"))
            .header("Authorization", format!("Device {token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(anonymous.status().as_u16(), 200);
        assert!(raw.exists(&anonymous_address).unwrap());
        owner.batch_execute(
            "ALTER TABLE mp_auth.revocation_job ADD CONSTRAINT reject_host_session_cache_fixture
             CHECK (reason <> 'host_session_revoked') NOT VALID"
        ).unwrap();
        let failed = revoke(30).send().await.unwrap();
        assert_eq!(failed.status().as_u16(), 503);
        owner.batch_execute(
            "ALTER TABLE mp_auth.revocation_job DROP CONSTRAINT reject_host_session_cache_fixture"
        ).unwrap();
        assert!(
            raw.exists(&bound_address).unwrap(),
            "R5 rollback must retain the cached binding"
        );
        assert!(
            raw.exists(&access_addresses[0]).unwrap(),
            "R5 rollback must retain the access-token hint"
        );
        for offset in [20, 21] {
            let revoked = revoke(offset).send().await.unwrap();
            assert_eq!(revoked.status().as_u16(), 200);
            let revoked: Value = revoked.json().await.unwrap();
            assert_eq!(revoked["code"], 0);
            assert!(
                !raw.exists(&bound_address).unwrap(),
                "R5 must evict revoked session hints before returning"
            );
            assert!(
                raw.exists(&anonymous_address).unwrap(),
                "R5 must retain hints outside the revoked user scope"
            );
            assert!(
                !raw.exists(&access_addresses[0]).unwrap(),
                "R5 must evict the revoked access-token hint before returning"
            );
            assert!(
                raw.exists(&access_addresses[1]).unwrap(),
                "R5 must retain access-token hints outside the revoked host family"
            );
        }
        let invalidated = client
            .get(format!("{auth_origin}/oauth2/session"))
            .header("Authorization", format!("Device {bound_session}"))
            .send()
            .await
            .unwrap();
        assert_eq!(invalidated.status().as_u16(), 401);
        let invalidated: Value = invalidated.json().await.unwrap();
        assert_eq!(invalidated["code"], 3414);
        let revoked = diesel::sql_query(
            "SELECT NOT EXISTS (SELECT 1 FROM mp_dist.host_session WHERE tenant_id = $1 AND host_app_id = $2 AND user_id = $3)
                AND NOT EXISTS (SELECT 1 FROM mp_auth.device_key WHERE tenant_id = $1 AND host_app_id = $2 AND user_id = $3)
                AND EXISTS (SELECT 1 FROM mp_auth.consent WHERE tenant_id = $1 AND user_id = $3 AND revoked_at IS NULL)
                AND EXISTS (SELECT 1 FROM mp_auth.refresh_family WHERE id = $4 AND state = 'revoked' AND revoked_reason = 'host_session_revoked')
                AND EXISTS (SELECT 1 FROM mp_auth.access_token WHERE refresh_family_id = $4 AND revoked_at IS NOT NULL)
                AND (SELECT count(*) FROM mp_auth.revocation_job
                      WHERE tenant_id = $1 AND reason = 'host_session_revoked' AND state = 'done') = 1 AS ok",
        )
        .bind::<SqlUuid,_>(tenant).bind::<SqlUuid,_>(host).bind::<SqlUuid,_>(mapped_user)
        .bind::<SqlUuid,_>(family).get_result::<Check>(&mut owner).unwrap();
        assert!(revoked.ok);

        let next_host: Value = signed_at(
            &client,
            &origin,
            HOST_SESSION,
            &credential.host_key,
            &signing_key,
            &json!({"host_user_id": "device-binding-user"}),
            request_ts + 22,
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let next_host = next_host["data"]["host_user_token"].as_str().unwrap();
        let again: Value = challenge_for(id, 23)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let again = again["data"]["challenge"].as_str().unwrap();
        let rebound: Value = redeem(id, again, Some(next_host), 24)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(rebound["data"]["user_ref"], bound_user_ref);
        let consent = diesel::sql_query(
            "SELECT revoked_at IS NULL AS ok FROM mp_auth.consent
                                        WHERE tenant_id = $1 AND user_id = $2 AND miniapp_id = $3",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(mapped_user)
        .bind::<SqlUuid, _>(consent_target)
        .get_result::<Check>(&mut owner)
        .unwrap();
        assert!(consent.ok);
    }
    let user = Uuid::now_v7();
    let user_ref = PublicIdKind::EndUser.encode(user.as_u128());
    owner
        .batch_execute(&format!(
            "INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source)
               VALUES ('{user}','{tenant}','{user_ref}','native');
             UPDATE mp_auth.device_key SET user_id = '{user}', bound_host_session_id = NULL WHERE id = '{device}';"
        ))
        .unwrap();
    let session = DeviceSessionRepository::issue(
        &mut owner,
        DeviceScope {
            tenant_id: tenant,
            host_app_id: host,
        },
        DeviceSessionProof {
            device_key_id: device,
            public_key: public_key.as_slice().try_into().unwrap(),
            host_session_id: None,
            host_key_environment: "production",
        },
        Utc::now(),
    )
    .unwrap();
    let current_session = || {
        client.get(format!("{origin}/oauth2/session")).header(
            "Authorization",
            format!("Device {}", session.token.expose()),
        )
    };
    let current = current_session().send().await.unwrap();
    let current_status = current.status().as_u16();
    let current: Value = current.json().await.unwrap();
    assert_eq!(current_status, 200, "{current}");
    assert_eq!(current["data"]["user_ref"], user_ref);
    assert!(!current.to_string().contains(&user.to_string()));

    #[cfg(feature = "redis-cache")]
    let (mut session_cache, session_address, cached_binding) = {
        let mut cache = mp_infra::redis_state::RedisStateClient::open(&redis_url)
            .unwrap()
            .connect()
            .unwrap();
        let address = format!("{namespace}dv:{}", hex::encode(session.token.hash()));
        let ttl = cache.ttl(&address).unwrap();
        assert!(
            (1..=60).contains(&ttl),
            "an active device session must be cached for at most 60 seconds"
        );
        let binding = cache.get_bytes(&address).unwrap().unwrap();
        assert!(!binding
            .windows(session.token.expose().len())
            .any(|candidate| candidate == session.token.expose().as_bytes()));
        owner
            .batch_execute(
                "REVOKE EXECUTE ON FUNCTION mp_auth.resolve_device_session(bytea,timestamptz)
                 FROM mp_auth_app",
            )
            .unwrap();
        let hot = current_session().send().await.unwrap();
        owner
            .batch_execute(
                "GRANT EXECUTE ON FUNCTION mp_auth.resolve_device_session(bytea,timestamptz)
                 TO mp_auth_app",
            )
            .unwrap();
        assert_eq!(hot.status(), reqwest::StatusCode::OK);
        let hot: Value = hot.json().await.unwrap();
        assert_eq!(hot["data"], current["data"]);
        (cache, address, binding)
    };

    body["sdk"] = json!("1.1");
    let again: Value = send(&body).send().await.unwrap().json().await.unwrap();
    assert_eq!(again["code"], 0);
    assert_eq!(again["data"]["device_key_ref"], id);
    let tenant_envelope =
        diesel::sql_query("SELECT tenant_key_enc FROM public.tenants WHERE id = $1")
            .bind::<SqlUuid, _>(tenant)
            .get_result::<TenantEnvelope>(&mut owner)
            .unwrap();
    let key = kms
        .unwrap(TENANT_WRAP_REF, &tenant_envelope.tenant_key_enc)
        .await
        .unwrap();
    let key: &[u8; 32] = key.as_slice().try_into().unwrap();
    let digest = device_hash(key, "fixture-native-device");
    let stored = diesel::sql_query(
        "SELECT (SELECT count(*) FROM mp_auth.device_key
                 WHERE tenant_id = $1 AND host_app_id = $2 AND device_hash = $3) = 1 AND EXISTS (
           SELECT 1 FROM mp_auth.device_key
           WHERE tenant_id = $1 AND host_app_id = $2 AND device_hash = $3 AND public_key = $4
             AND platform = 'web' AND sdk_version = '1.1'
         ) AS ok",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(host)
    .bind::<Binary, _>(digest.as_slice())
    .bind::<Binary, _>(public_key.as_slice())
    .get_result::<Check>(&mut owner)
    .unwrap();
    assert!(stored.ok);

    let replacement =
        hex::decode("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c").unwrap();
    body["public_key"] = json!(URL_SAFE_NO_PAD.encode(replacement));
    #[cfg(feature = "redis-cache")]
    let r4_access_addresses = {
        let family = Uuid::now_v7();
        owner
            .batch_execute(&format!(
                "INSERT INTO mp_auth.refresh_family
                 (id,tenant_id,user_id,client_id,device_key_id,absolute_expires_at)
               VALUES ('{family}','{tenant}','{user}','client','{device}',now()+interval '1 day');
             INSERT INTO mp_auth.access_token
                 (token_hash,tenant_id,kind,user_id,client_id,scopes,refresh_family_id,expires_at)
               VALUES (decode(repeat('88',32),'hex'),'{tenant}','user','{user}',
                       'client',ARRAY['im.session'],'{family}',now()+interval '15 minutes'),
                      (decode(repeat('89',32),'hex'),'{tenant}','user','{user}',
                       'client',ARRAY['im.session'],NULL,now()+interval '15 minutes');"
            ))
            .unwrap();
        let addresses = ["88", "89"].map(|byte| format!("{namespace}at:{}", byte.repeat(32)));
        for address in &addresses {
            session_cache
                .set_bytes(address, b"credential binding")
                .unwrap();
            session_cache.set_expiry(address, 60).unwrap();
        }
        addresses
    };
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    let (mut redis, prior_addresses) = {
        use mp_kernel::ids::{OpaqueToken, TokenPrefix};

        let mut redis = mp_infra::redis_state::RedisStateClient::open(&redis_url)
            .unwrap()
            .connect()
            .unwrap();
        let mut addresses = Vec::new();
        for registration in [&first, &again] {
            let mt = registration["data"]["manifest_token"].as_str().unwrap();
            let result: Value = client
                .get(format!("{origin}/v1/dist/apps/fixture/manifest"))
                .query(&[("mt", mt)])
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(result["code"], 3000);
            let digest = OpaqueToken::presented_hash(TokenPrefix::Manifest, mt).unwrap();
            let address = format!("{namespace}mt:{}", hex::encode(digest));
            assert!(redis.exists(&address).unwrap());
            addresses.push(address);
        }
        owner
            .batch_execute(
                "ALTER TABLE mp_auth.revocation_job ADD CONSTRAINT reject_r4_cache_fixture
             CHECK (reason <> 'device_revoked') NOT VALID",
            )
            .unwrap();
        let rejected = signed_at(
            &client,
            &origin,
            PATH,
            &credential.host_key,
            &signing_key,
            &body,
            Utc::now().timestamp() + 10,
        )
        .send()
        .await
        .unwrap();
        assert_eq!(rejected.status().as_u16(), 503);
        owner
            .batch_execute(
                "ALTER TABLE mp_auth.revocation_job DROP CONSTRAINT reject_r4_cache_fixture",
            )
            .unwrap();
        for address in &addresses {
            assert!(
                redis.exists(address).unwrap(),
                "rollback must retain the active hint"
            );
        }
        assert!(session_cache.exists(&session_address).unwrap());
        assert!(
            session_cache.exists(&r4_access_addresses[0]).unwrap(),
            "R4 rollback must retain the access-token hint"
        );
        (redis, addresses)
    };
    let changed: Value = send(&body).send().await.unwrap().json().await.unwrap();
    assert_eq!(changed["code"], 0);
    assert_eq!(changed["data"]["device_key_ref"], id);
    #[cfg(feature = "redis-cache")]
    {
        assert!(
            !session_cache.exists(&session_address).unwrap(),
            "R4 must evict the device-session hint before returning"
        );
        assert!(
            !session_cache.exists(&r4_access_addresses[0]).unwrap(),
            "R4 must evict the revoked access-token hint before returning"
        );
        assert!(
            session_cache.exists(&r4_access_addresses[1]).unwrap(),
            "R4 must retain access-token hints outside the revoked device family"
        );
        // Simulate an in-flight pre-commit read writing a stale hint after eviction.
        session_cache
            .set_bytes(&session_address, &cached_binding)
            .unwrap();
        session_cache.set_expiry(&session_address, 60).unwrap();
    }
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    for address in &prior_addresses {
        assert!(
            !redis.exists(address).unwrap(),
            "R4 must evict prior hints before returning"
        );
    }
    let old_session = current_session().send().await.unwrap();
    assert_eq!(old_session.status().as_u16(), 401);
    let old_session: Value = old_session.json().await.unwrap();
    assert_eq!(old_session["code"], 3414);
    #[cfg(feature = "redis-cache")]
    assert!(
        !session_cache.exists(&session_address).unwrap(),
        "live confirmation must discard a reinserted hint for a revoked session"
    );
    for registration in [first, again] {
        let mt = registration["data"]["manifest_token"].as_str().unwrap();
        let old_token = client
            .get(format!("{origin}/v1/dist/apps/fixture/manifest"))
            .query(&[("mt", mt)])
            .send()
            .await
            .unwrap();
        let status = old_token.status().as_u16();
        if !cfg!(feature = "miniapp-distribution") {
            assert!(
                old_token.headers().contains_key("ratelimit-limit"),
                "an unmounted manifest route must still use the generic quota"
            );
        }
        let old_token: Value = old_token.json().await.unwrap();
        if cfg!(feature = "miniapp-distribution") {
            assert_eq!(status, 401);
            assert_eq!(old_token["code"], 3404);
            assert_eq!(old_token["details"]["reason"], "revoked");
        } else {
            assert_eq!(status, 404);
            assert_eq!(old_token["code"], 1002);
        }
    }
}
