//! SA-01 uses the production write APIs, the native indexer and signed distribution requests.

#[path = "../support/signed_search_host.rs"]
mod signed_search_host;

use super::*;
use mp_server::{
    db::DbPool,
    repository::diesel_impl::manifest_token::{IssuedManifestToken, ManifestTokenRepository},
    search::{
        client::SearchClient, config::SearchBackend, indexer::SearchIndexer,
        schema::projection_schema,
    },
    search_index::IndexKind,
    security::{
        host_signature::{sign, HostSignatureRequest},
        kms::{KmsEnvelope, LocalKmsEnvelope},
    },
    worker::{lease, Worker, WorkerCtx},
};
use std::sync::Arc;

const PREFIX: &str = "mp_sa01_";
const HOST_WRAP_REF: &str = "local:sa01-host";
const SEARCH_TERM: &str = "Atlas";

/// Captures the exact business outbox generation and the indexer's acknowledgement.
#[derive(Debug, QueryableByName)]
struct ProjectionReceipt {
    #[diesel(sql_type = BigInt)]
    generation: i64,
    #[diesel(sql_type = Bool)]
    processed: bool,
}

/// Looks up projection activity written by the authenticated application workflow.
fn outbox(db: &mut PgConnection, tenant: Uuid, app: Uuid) -> Vec<ProjectionReceipt> {
    diesel::sql_query(
        "SELECT generation,processed_at IS NOT NULL AS processed FROM mp_search.search_outbox
          WHERE tenant_id=$1 AND index='miniapps' AND doc_id=$2 ORDER BY generation",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(app.to_string())
    .load(db)
    .unwrap()
}

/// Leases the real indexer with a PostgreSQL service account restricted to its worker role.
fn indexer_context(
    db: &mut PgConnection,
    database_url: &str,
    indexer: &SearchIndexer,
) -> WorkerCtx {
    let role = format!("sa01_worker_{}", Uuid::new_v4().simple());
    db.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_platform_app,mp_search_worker TO {role};"
    ))
    .unwrap();
    let mut url = reqwest::Url::parse(database_url).unwrap();
    url.set_username(&role).unwrap();
    let pool = DbPool::builder()
        .max_size(2)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        indexer.name(),
        &role,
        Duration::from_secs(60),
    )
    .unwrap()
    .unwrap();
    WorkerCtx {
        pool,
        name: indexer.name(),
        domain: indexer.domain(),
        holder: role,
        fencing,
        cancel: tokio_util::sync::CancellationToken::new(),
    }
}

/// Checks the actual distribution search response for the named fixture.
async fn search(
    client: &reqwest::Client,
    origin: &str,
    key: &str,
    signing_key: &[u8; 32],
    step: &str,
) -> Vec<Value> {
    let url = signed_search_host::search_url_for(
        origin,
        key,
        signing_key,
        &[("q", SEARCH_TERM), ("probe", step)],
    );
    let response = client.get(url).send().await.unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::OK, &json!(0)),
        "{step}: {body}"
    );
    body["data"]["items"].as_array().unwrap().clone()
}

/// Sends the production host-signed startup check using the registered device.
async fn launch(
    client: &reqwest::Client,
    origin: &str,
    key: &str,
    signing_key: &[u8; 32],
    app: &str,
    device: Uuid,
    installed: i64,
) -> Value {
    const PATH: &str = "/v1/dist/launch:check";
    let payload = json!({
        "app_id":app, "device_key_ref":PublicIdKind::DeviceKey.encode(device.as_u128()),
        "installed_version_code":installed, "request_id": Uuid::now_v7(),
    })
    .to_string();
    let timestamp = chrono::Utc::now().timestamp().to_string();
    let signature = sign(
        signing_key,
        &HostSignatureRequest {
            method: "POST",
            path: PATH,
            query: "",
            timestamp: &timestamp,
            body: payload.as_bytes(),
        },
    )
    .unwrap();
    let response = client
        .post(format!("{origin}{PATH}"))
        .header("content-type", "application/json")
        .header("x-host-key", key)
        .header("x-host-ts", timestamp)
        .header("x-host-sign", signature)
        .header("x-dimina-version", "2.0.0")
        .body(payload)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::OK, &json!(0)),
        "{body}"
    );
    body["data"].clone()
}

/// Fetches the manifest with the same credential across publication and delisting.
async fn manifest(
    client: &reqwest::Client,
    origin: &str,
    app: &str,
    credential: &IssuedManifestToken,
) -> (StatusCode, Value) {
    let response = client
        .get(format!("{origin}/v1/dist/apps/{app}/manifest"))
        .query(&[("mt", credential.token.expose())])
        .send()
        .await
        .unwrap();
    (response.status(), response.json().await.unwrap())
}

/// Proves listing, versions and all effects were committed or replayed together.
fn assert_delisted(db: &mut PgConnection, tenant: Uuid, app: Uuid, app_ref: &str, code: i64) {
    #[derive(QueryableByName)]
    struct State {
        #[diesel(sql_type = Bool)]
        valid: bool,
    }
    let state = diesel::sql_query(
        "SELECT (
           (SELECT listing='delisted' AND listing_reason='Paused by owner' AND revision=8
            FROM mp_miniapp.miniapp WHERE tenant_id=$1 AND id=$2)
           AND (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2 AND state='active')=2
           AND (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2 AND slot='stable'
                AND state='active' AND version_code=$4)=1
           AND (SELECT count(*) FROM mp_miniapp.miniapp_version WHERE tenant_id=$1 AND miniapp_id=$2 AND state='offline')=2
           AND (SELECT count(*) FROM mp_release.release_event WHERE tenant_id=$1 AND miniapp_id=$2 AND kind='delist')=1
           AND (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND resource_ref=$3 AND action='dev.apps.delist')=1
           AND (SELECT count(*) FROM mp_analytics.analytics_outbox WHERE tenant_id=$1 AND event='ListingChanged')=1
           AND (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id=$1 AND event='app.listing_changed')=1
           AND (SELECT count(*) FROM mp_notify.inbox_item WHERE tenant_id=$1 AND kind='app.listing_changed')=1
        ) AS valid",
    )
    .bind::<SqlUuid, _>(tenant).bind::<SqlUuid, _>(app).bind::<Text, _>(app_ref)
    .bind::<BigInt, _>(code).get_result::<State>(db).unwrap();
    assert!(
        state.valid,
        "delisting must preserve active slots and write each effect once"
    );
}

/// Runs both publication and delisting through HTTP, with a paused projection between the commands.
#[rstest::rstest]
#[case::typesense("TYPESENSE", "typesense", SearchBackend::Typesense)]
#[case::meilisearch("MEILISEARCH", "meilisearch", SearchBackend::Meilisearch)]
#[actix_web::test]
async fn should_publish_and_delist_via_native_search_projection(
    #[case] fixture_engine: &str,
    #[case] engine: &str,
    #[case] backend: SearchBackend,
) {
    let (database_url, mut db, tenant) = fixture();
    let app = Uuid::now_v7();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let org = Uuid::now_v7();
    let host = Uuid::now_v7();
    let device = Uuid::now_v7();
    let writer_url = reqwest::Url::parse(&database_url).unwrap();
    let writer = writer_url.username();
    db.batch_execute(&format!(
        "GRANT mp_release_app,mp_dist_app TO {writer};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:81','developer_account','{tenant}');
         INSERT INTO mp_saas.tenant_plan (name,is_default,storage_quota_gb) VALUES ('SA-01 test',true,1);
         INSERT INTO public.users(id,tenant_id,username,email,password_hash,account_kind)
            VALUES (85,'{tenant}','fixture-viewer','viewer@fixture.invalid','fixture','developer');
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state)
            VALUES ('{org}','{tenant}','sa01-org','SA-01 Org',81,'active');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role) VALUES ('{org}',81,'owner'),('{org}',85,'viewer');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state,revision)
            VALUES ('{app}','{tenant}','{org}','{app_ref}','Atlas Notes','active',5);
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
            VALUES ('{host}','{tenant}','sa01-host','SA-01 host',ARRAY['ios']);
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,platform)
            VALUES ('{device}','{tenant}','{host}',decode(repeat('ab',32),'hex'),decode(repeat('cd',32),'hex'),'ios');
         INSERT INTO mp_release.miniapp_host_binding(tenant_id,miniapp_id,host_app_id,state)
            VALUES ('{tenant}','{app}','{host}','approved');
         INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events)
            VALUES ('{tenant}','{app}','production','sa01-webhook','https://fixture.invalid/one',ARRAY['app.listing_changed']);"
    )).unwrap();

    let directory = tempfile::tempdir().unwrap();
    let (stable, _) = seed_version(&mut db, directory.path(), tenant, app, "1.0.0");
    let (candidate, _) = seed_version(&mut db, directory.path(), tenant, app, "1.1.0");
    let endpoint = std::env::var(format!("MP_TEST_{fixture_engine}_URL")).unwrap();
    assert_eq!(
        reqwest::Url::parse(&endpoint).unwrap().host_str(),
        Some("127.0.0.1")
    );
    let engine_key = std::env::var(format!("MP_TEST_{fixture_engine}_API_KEY")).unwrap();
    let index = Arc::new(
        SearchClient::configured(
            Default::default(),
            backend,
            Some(&endpoint),
            Some(&engine_key),
        )
        .await
        .unwrap(),
    );
    let alias = IndexKind::MiniApps.alias(PREFIX, tenant);
    let locales = ["zh-CN", "en-US", "ja-JP"].map(str::to_owned);
    let schema = projection_schema(IndexKind::MiniApps, PREFIX, tenant, 0, &locales).unwrap();
    index.create_index(&schema).await.unwrap();
    index.swap_alias(&alias, &schema.name).await.unwrap();

    let redis = std::env::var("MP_TEST_REDIS_URL").unwrap();
    let prefix = format!("release-sa01-{tenant}");
    let cache = CacheClient::open(
        &redis,
        CacheKeyspace::new("development", Some(&prefix)).unwrap(),
    )
    .unwrap();
    let indexer = SearchIndexer::new(index.clone(), cache, PREFIX.into(), locales.into());
    let ctx = indexer_context(&mut db, &database_url, &indexer);
    let kms_path = directory.path().join("kms.key");
    fs::write(&kms_path, [91; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_path).unwrap();
    let envelope = kms.wrap("console-fixture-cdn", &[17; 32]).await.unwrap();
    fs::write(directory.path().join("cdn.envelope"), envelope).unwrap();
    let (host_key, signing_key) =
        signed_search_host::seed_host_key(&mut db, &kms, host, HOST_WRAP_REF).await;
    let (mut server, captcha, client, origin) = running_console_with_settings(
        &database_url,
        directory.path(),
        &redis,
        &prefix,
        &[
            ("PACKAGE_BUCKET", "private"),
            ("SEARCH_ENGINE", engine),
            ("SEARCH_URL", &endpoint),
            ("SEARCH_API_KEY", &engine_key),
            ("SEARCH_INDEX_PREFIX", PREFIX),
            ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
        ],
    )
    .await;
    let token = developer_token(&client, &origin).await;
    let create_url = format!("{origin}/api/v1/dev/apps/{app_ref}/releases");
    let delist_url = format!("{origin}/api/v1/dev/apps/{app_ref}:delist");
    let reason = json!({"reason":"  Paused by owner  "});
    let (_, unlisted, _) = publish(&client, &delist_url, &token, Uuid::now_v7(), &reason).await;
    assert_eq!(unlisted["code"], 3300, "{unlisted}");
    assert!(outbox(&mut db, tenant, app).is_empty());
    assert!(search(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        "unpublished"
    )
    .await
    .is_empty());

    let (status, stable_release, _) = publish(
        &client,
        &create_url,
        &token,
        Uuid::now_v7(),
        &json!({"version_ref":stable,"ratio":100,"expected_revision":5}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stable_release}");
    let code = stable_release["data"]["release"]["version_code"]
        .as_i64()
        .unwrap();
    let (status, grey, _) = publish(
        &client,
        &create_url,
        &token,
        Uuid::now_v7(),
        &json!({"version_ref":candidate,"ratio":1,"expected_revision":6}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{grey}");
    let before = outbox(&mut db, tenant, app);
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|receipt| !receipt.processed));
    assert!(indexer.tick(&ctx).await.unwrap() >= 1);
    let projected = outbox(&mut db, tenant, app);
    assert!(
        projected.iter().all(|receipt| receipt.processed),
        "{projected:?}"
    );
    let live_generation = projected.last().unwrap().generation;
    let app_doc = index.get_document(&alias, &app.to_string()).await.unwrap();
    assert_eq!(app_doc["listing"], "listed");
    assert_eq!(app_doc["generation"], live_generation);
    let found = search(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        "published",
    )
    .await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["appId"], app_ref);
    assert_eq!(found[0]["versionCode"], code);

    let credential = ManifestTokenRepository::issue(
        &mut PgConnection::establish(&database_url).unwrap(),
        tenant,
        host,
        device,
        chrono::Utc::now(),
    )
    .unwrap();
    let visible = manifest(&client, &origin, &app_ref, &credential).await;
    assert_eq!(visible.0, StatusCode::OK, "{visible:?}");
    let launching = launch(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        &app_ref,
        device,
        code,
    )
    .await;
    assert_eq!(launching["allowed"], true, "{launching}");

    let (status, blank, _) = publish(
        &client,
        &delist_url,
        &token,
        Uuid::now_v7(),
        &json!({"reason":"  "}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{blank}");
    db.batch_execute(&format!("UPDATE mp_developer.developer_member SET role='viewer' WHERE org_id='{org}' AND user_id=81")).unwrap();
    let (_, denied, _) = publish(&client, &delist_url, &token, Uuid::now_v7(), &reason).await;
    assert_eq!(denied["code"], 1103, "{denied}");
    db.batch_execute(&format!(
        "UPDATE mp_developer.developer_member SET role='admin' WHERE org_id='{org}' AND user_id=81"
    ))
    .unwrap();

    let request = Uuid::now_v7();
    db.batch_execute(
        "ALTER TABLE mp_notify.inbox_item ADD CONSTRAINT reject_sa01_listing
           CHECK(kind <> 'app.listing_changed') NOT VALID",
    )
    .unwrap();
    let (_, failed, _) = publish(&client, &delist_url, &token, request, &reason).await;
    assert_eq!(
        failed["code"],
        mp_server::errors::ErrorCode::General as i32,
        "{failed}"
    );
    assert_eq!(outbox(&mut db, tenant, app).len(), 2);
    assert_eq!(
        search(
            &client,
            &origin,
            &host_key.host_key,
            &signing_key,
            "rolled-back"
        )
        .await
        .len(),
        1
    );
    db.batch_execute("ALTER TABLE mp_notify.inbox_item DROP CONSTRAINT reject_sa01_listing")
        .unwrap();
    let (status, delisted, replay) = publish(&client, &delist_url, &token, request, &reason).await;
    assert_eq!((status, replay), (StatusCode::OK, false), "{delisted}");
    assert_eq!(delisted["data"]["listing"], "delisted");
    assert_eq!(delisted["data"]["revision"], 8);
    assert!(delisted["data"]["event_ref"]
        .as_str()
        .unwrap()
        .parse::<i64>()
        .is_ok());
    assert_eq!(
        publish(&client, &delist_url, &token, request, &reason).await,
        (StatusCode::OK, delisted, true)
    );

    let stale = index.get_document(&alias, &app.to_string()).await.unwrap();
    assert_eq!(stale["listing"], "listed");
    assert!(
        search(&client, &origin, &host_key.host_key, &signing_key, "stale")
            .await
            .is_empty()
    );
    let hidden = manifest(&client, &origin, &app_ref, &credential).await;
    assert_eq!(
        (hidden.0, &hidden.1["code"]),
        (StatusCode::NOT_FOUND, &json!(3301)),
        "{hidden:?}"
    );
    let blocked = launch(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        &app_ref,
        device,
        code,
    )
    .await;
    assert_eq!(
        (
            blocked["allowed"].as_bool(),
            blocked["reason"].as_str(),
            blocked["action"].as_str()
        ),
        (Some(false), Some("delisted"), Some("keep")),
        "{blocked}"
    );

    assert_delisted(&mut db, tenant, app, &app_ref, code);
    let pending = outbox(&mut db, tenant, app);
    assert_eq!(pending.len(), 3);
    assert!(!pending[2].processed && pending[2].generation > live_generation);
    assert_eq!(indexer.tick(&ctx).await.unwrap(), 1);
    let receipt = outbox(&mut db, tenant, app);
    assert!(receipt.iter().all(|entry| entry.processed), "{receipt:?}");
    let latest = index.get_document(&alias, &app.to_string()).await.unwrap();
    assert_eq!(latest["listing"], "delisted");
    assert_eq!(latest["generation"], receipt[2].generation);
    assert!(search(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        "projected"
    )
    .await
    .is_empty());
    eprintln!("SA-01 {engine}: stable={code}, published_generation={live_generation}, delisted_generation={}, search_hits=1/0/0, manifest=3301, launch=keep",receipt[2].generation);

    server.kill().await.unwrap();
    captcha.stop(true).await;
    index.delete_index(&schema.name).await.unwrap();
}

/// A fresh worker projects a committed publication even after the API process loses its local bus.
#[rstest::rstest]
#[case::typesense("TYPESENSE", "typesense", SearchBackend::Typesense)]
#[case::meilisearch("MEILISEARCH", "meilisearch", SearchBackend::Meilisearch)]
#[actix_web::test]
async fn should_project_search_after_crash_before_bus_delivery(
    #[case] fixture_engine: &str,
    #[case] engine: &str,
    #[case] backend: SearchBackend,
) {
    let (database_url, mut db, tenant) = fixture();
    let app = Uuid::now_v7();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let org = Uuid::now_v7();
    let host = Uuid::now_v7();
    let mut worker_url = reqwest::Url::parse(&database_url).unwrap();
    let api_role = worker_url.username();
    let worker_role = format!("search_recovery_{}", Uuid::new_v4().simple());
    db.batch_execute(&format!(
        "GRANT mp_release_app TO {api_role};
         CREATE ROLE {worker_role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_identity_app,mp_platform_app,mp_search_worker TO {worker_role};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:81','developer_account','{tenant}');
         INSERT INTO mp_saas.tenant_plan (name,is_default,storage_quota_gb) VALUES ('Search recovery',true,1);
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state)
            VALUES ('{org}','{tenant}','search-recovery-org','Search recovery org',81,'active');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role) VALUES ('{org}',81,'owner');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state,revision)
            VALUES ('{app}','{tenant}','{org}','{app_ref}','Crash recovery notes','active',5);
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
            VALUES ('{host}','{tenant}','search-recovery-host','Search recovery host',ARRAY['web']);
         INSERT INTO mp_release.miniapp_host_binding (tenant_id,miniapp_id,host_app_id,state)
            VALUES ('{tenant}','{app}','{host}','approved');"
    )).unwrap();
    worker_url.set_username(&worker_role).unwrap();

    let endpoint = std::env::var(format!("MP_TEST_{fixture_engine}_URL")).unwrap();
    assert_eq!(
        reqwest::Url::parse(&endpoint).unwrap().host_str(),
        Some("127.0.0.1")
    );
    let engine_key = std::env::var(format!("MP_TEST_{fixture_engine}_API_KEY")).unwrap();
    let index = SearchClient::configured(
        Default::default(),
        backend,
        Some(&endpoint),
        Some(&engine_key),
    )
    .await
    .unwrap();
    let index_prefix = "mp_search_crash_contract_";
    let alias = IndexKind::MiniApps.alias(index_prefix, tenant);
    assert!(index.get_alias(&alias).await.unwrap().is_none());
    let redis = std::env::var("MP_TEST_REDIS_URL").unwrap();
    let cache_prefix = format!("search-crash-contract-{tenant}");
    let api_dir = tempfile::tempdir().unwrap();
    let (version, _) = seed_version(&mut db, api_dir.path(), tenant, app, "1.0.0");
    let (mut api, captcha, client, origin) = running_console_with_settings(
        &database_url,
        api_dir.path(),
        &redis,
        &cache_prefix,
        &[("PACKAGE_BUCKET", "private"), ("MQ_BACKEND", "basu")],
    )
    .await;
    let token = developer_token(&client, &origin).await;
    let (status, response, replayed) = publish(
        &client,
        &format!("{origin}/api/v1/dev/apps/{app_ref}/releases"),
        &token,
        Uuid::now_v7(),
        &json!({"version_ref":version,"ratio":100,"expected_revision":5}),
    )
    .await;
    assert_eq!((status, replayed), (StatusCode::OK, false), "{response}");
    let version_code = response["data"]["release"]["version_code"]
        .as_i64()
        .unwrap();
    let api_pid = api.id().unwrap();
    // No indexer has started. Force-kill the API and its in-process Basu bus after the commit.
    api.kill().await.unwrap();
    assert!(!api.wait().await.unwrap().success());
    captcha.stop(true).await;
    let pending = outbox(&mut db, tenant, app);
    let [pending] = pending.as_slice() else {
        panic!("exactly one projection must survive the API crash: {pending:?}");
    };
    assert!(pending.generation > 0 && !pending.processed, "{pending:?}");
    assert!(
        index.get_alias(&alias).await.unwrap().is_none(),
        "no projection before worker startup"
    );

    let worker_dir = tempfile::tempdir().unwrap();
    let worker_port = TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut worker = adapter_startup::spawn_server(
        worker_dir.path(),
        worker_url.as_str(),
        worker_port,
        &[
            ("MP_ROLE", "worker"),
            ("MQ_BACKEND", "basu"),
            ("REDIS_URL", &redis),
            ("REDIS_KEY_PREFIX", &cache_prefix),
            ("SEARCH_ENGINE", engine),
            ("SEARCH_URL", &endpoint),
            ("SEARCH_API_KEY", &engine_key),
            ("SEARCH_INDEX_PREFIX", index_prefix),
        ],
    );
    assert_ne!(worker.id(), Some(api_pid));
    let recovered = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            assert!(
                worker.try_wait().unwrap().is_none(),
                "search worker exited: {}",
                fs::read_to_string(worker_dir.path().join("stderr.log")).unwrap()
            );
            let rows = outbox(&mut db, tenant, app);
            let [row] = rows.as_slice() else {
                panic!("recovery changed the outbox identity: {rows:?}")
            };
            assert_eq!(row.generation, pending.generation);
            if row.processed {
                break row.generation;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the independent search worker must acknowledge the committed outbox");
    let document = index.get_document(&alias, &app.to_string()).await.unwrap();
    assert_eq!(document["app_id"], app_ref);
    assert_eq!(document["listing"], "listed");
    assert_eq!(document["version_code"], version_code);
    assert_eq!(document["generation"], recovered);
    worker.kill().await.unwrap();
    let physical = index.get_alias(&alias).await.unwrap().unwrap();
    index.delete_index(&physical).await.unwrap();
    println!(
        "SEARCH_AFTER_API_CRASH_PASS engine={engine} generation={recovered} version={version_code}"
    );
}
