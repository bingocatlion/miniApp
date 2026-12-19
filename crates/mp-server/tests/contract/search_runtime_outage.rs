//! Runtime search coverage across a real transport outage and recovery.

#[path = "../support/fixture_proxy.rs"]
mod fixture_proxy;
#[path = "../support/signed_search_host.rs"]
mod signed_search_host;

use std::collections::BTreeSet;

use diesel::{connection::SimpleConnection, PgConnection};
use mp_kernel::ids::PublicIdKind;
use mp_server::{
    search::{
        client::SearchClient,
        config::{SearchBackend, SearchConfig},
        document::{DocBuilder, DocumentChange},
        projection::{self, ProjectionKey},
        schema::projection_schema,
    },
    search_index::IndexKind,
    security::kms::LocalKmsEnvelope,
};
use reqwest::StatusCode;
use serde_json::{json, Value};
use uuid::Uuid;

use super::{fixture, get_console, post, running_console_with_settings, PASSWORD};
use fixture_proxy::FixtureProxy;
use signed_search_host::{search_url_for, seed_host_key};

const INDEX_PREFIX: &str = "mp_outage_contract_";
const HOST_WRAP_REF: &str = "local:search-outage-host";

/// Search switches to scoped PostgreSQL pages while the socket is down and resumes after reconnecting.
#[rstest::rstest]
#[case::typesense("TYPESENSE", "typesense", SearchBackend::Typesense)]
#[case::meilisearch("MEILISEARCH", "meilisearch", SearchBackend::Meilisearch)]
#[actix_web::test]
async fn should_keep_console_search_available_when_the_configured_engine_disconnects(
    #[case] fixture_engine: &str,
    #[case] engine: &str,
    #[case] backend: SearchBackend,
) {
    // given
    let (database_url, mut db, tenant) = fixture();
    let writer = reqwest::Url::parse(&database_url).unwrap();
    let host = seed_search_rows(&mut db, tenant, writer.username());
    let endpoint = std::env::var(format!("MP_TEST_{fixture_engine}_URL")).unwrap();
    let engine_url = reqwest::Url::parse(&endpoint).unwrap();
    assert_eq!(engine_url.host_str(), Some("127.0.0.1"));
    let upstream = ([127, 0, 0, 1], engine_url.port().unwrap()).into();
    let key = std::env::var(format!("MP_TEST_{fixture_engine}_API_KEY")).unwrap();
    let index = SearchClient::configured(
        SearchConfig::default(),
        backend,
        Some(&endpoint),
        Some(&key),
    )
    .await
    .unwrap();
    let indices = publish_fixture_indices(&index, &mut db, tenant).await;
    let proxy = FixtureProxy::start(upstream).await;
    let address = proxy.address;
    let proxy_url = format!("http://{address}");
    let redis = std::env::var("MP_TEST_REDIS_URL").unwrap();
    let prefix = format!("console-search-outage-{tenant}");
    let directory = tempfile::tempdir().unwrap();
    let (mut server, captcha, client, origin) = running_console_with_settings(
        &database_url,
        directory.path(),
        &redis,
        &prefix,
        &[
            ("SEARCH_ENGINE", engine),
            ("SEARCH_URL", &proxy_url),
            ("SEARCH_API_KEY", &key),
            ("SEARCH_INDEX_PREFIX", INDEX_PREFIX),
            ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
        ],
    )
    .await;
    let kms =
        LocalKmsEnvelope::from_file("development", &directory.path().join("kms.key")).unwrap();
    let (host_key, signing_key) = seed_host_key(&mut db, &kms, host, HOST_WRAP_REF).await;
    let tokens = console_tokens(&client, &origin).await;

    // when / then: both engines return all matching rows to the correct console before the outage.
    assert_index_pages(&client, &origin, &tokens).await;
    assert_dist(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        "healthy",
        0,
    )
    .await;
    assert_metrics(&client, &origin, engine, 3, 0, 1).await;

    // Close every Search TCP connection while PostgreSQL and Redis continue serving this API.
    proxy.stop().await;
    assert_fallback_pages(&client, &origin, &tokens).await;
    assert_dist(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        "outage",
        3501,
    )
    .await;
    assert_metrics(&client, &origin, engine, 3, 9, 2).await;

    // Reopen the same address with the original index and keep the API process and tokens.
    let restored = FixtureProxy::start_at(address, upstream).await;
    assert_index_pages(&client, &origin, &tokens).await;
    assert_dist(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        "restored",
        0,
    )
    .await;
    assert_metrics(&client, &origin, engine, 6, 9, 3).await;
    server.kill().await.unwrap();
    captcha.stop(true).await;
    restored.stop().await;

    // Active configuration shutdown produces the distinct disabled response and metric label.
    let disabled_directory = tempfile::tempdir().unwrap();
    let (mut disabled, captcha, client, origin) = running_console_with_settings(
        &database_url,
        disabled_directory.path(),
        &redis,
        &format!("{prefix}-disabled"),
        &[
            ("SEARCH_ENGINE", "none"),
            ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
        ],
    )
    .await;
    let tokens = console_tokens(&client, &origin).await;
    assert_fallback_pages(&client, &origin, &tokens).await;
    assert_dist(
        &client,
        &origin,
        &host_key.host_key,
        &signing_key,
        "disabled",
        3500,
    )
    .await;
    assert_metrics(&client, &origin, "none", 0, 9, 0).await;
    disabled.kill().await.unwrap();
    captcha.stop(true).await;
    for index_name in indices {
        index.delete_index(&index_name).await.unwrap();
    }
}

/// Seeds matching, unauthorized and literal-wildcard rows under the console's real data model.
fn seed_search_rows(db: &mut PgConnection, tenant: Uuid, writer: &str) -> Uuid {
    let (other_tenant, plan, host) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let (own, peer, rival) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let [own_ref, peer_ref, rival_ref] =
        [own, peer, rival].map(|id| PublicIdKind::DeveloperOrg.encode(id.as_u128()));
    let (app, other_app, foreign_app) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let [app_ref, other_app_ref, foreign_app_ref] =
        [app, other_app, foreign_app].map(|id| PublicIdKind::MiniApp.encode(id.as_u128()));
    let extra_orgs = (2..24)
        .map(|i| {
            let id = Uuid::now_v7();
            let reference = PublicIdKind::DeveloperOrg.encode(id.as_u128());
            format!("('{id}','{tenant}','{reference}','Batch org {i}',83,'active')")
        })
        .collect::<Vec<_>>()
        .join(",");
    db.batch_execute(&format!(
        "GRANT mp_developer_app, mp_miniapp_app, mp_release_app, mp_dist_app TO {writer};
         INSERT INTO public.tenants(id,name,domain) VALUES ('{other_tenant}','Rival','outage-rival.invalid');
         INSERT INTO mp_saas.tenant_plan(id,name,search_tier) VALUES ('{plan}','Outage fixture','keyword');
         UPDATE public.tenants SET plan_id = '{plan}' WHERE id = '{tenant}';
         INSERT INTO public.casbin_rule(ptype,v0,v1,v2) VALUES
           ('g','u:81','developer_account','{tenant}'), ('g','u:83','tenant_auditor','{tenant}');
         INSERT INTO mp_developer.developer_org(id,tenant_id,org_ref,name,owner_user_id,state) VALUES
           ('{own}','{tenant}','{own_ref}','Batch org %_' || chr(92),81,'active'),
           ('{peer}','{tenant}','{peer_ref}','Batch peer org',83,'active'),
           ('{rival}','{other_tenant}','{rival_ref}','Batch foreign org',83,'active'),
           {extra_orgs};
         INSERT INTO mp_developer.developer_member(org_id,user_id,role,state) VALUES ('{own}',81,'viewer','active');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
           VALUES ('{host}','{tenant}','search-outage-host','Search host',ARRAY['web']);
         INSERT INTO mp_miniapp.miniapp(id,tenant_id,org_id,app_id,name,state,listing) VALUES
           ('{app}','{tenant}','{own}','{app_ref}','Weather Batch app','active','listed'),
           ('{other_app}','{tenant}','{peer}','{other_app_ref}','Batch peer app','draft','unlisted'),
           ('{foreign_app}','{other_tenant}','{rival}','{foreign_app_ref}','Batch foreign app','draft','unlisted');
         INSERT INTO mp_miniapp.package_artifact
           (tenant_id,miniapp_id,storage_key,sha256,size_bytes,main_size_bytes,file_count,app_config,pages,uploaded_by)
           SELECT tenant_id,id,app_id,decode(repeat('ab',32),'hex'),100,100,1,'{{}}',ARRAY['pages/index'],81 FROM mp_miniapp.miniapp;
         INSERT INTO mp_miniapp.miniapp_version(tenant_id,miniapp_id,package_id,version_name,submitted_by)
           SELECT tenant_id,miniapp_id,id,'Batch %_' || chr(92) || i,81
             FROM mp_miniapp.package_artifact CROSS JOIN generate_series(1,24) i WHERE miniapp_id='{app}';
         INSERT INTO mp_miniapp.miniapp_version(tenant_id,miniapp_id,package_id,version_name,submitted_by)
           SELECT tenant_id,miniapp_id,id,CASE WHEN miniapp_id='{app}' THEN 'Batch bare' ELSE 'Batch peer' END,81
             FROM mp_miniapp.package_artifact;
         INSERT INTO mp_release.release(tenant_id,miniapp_id,version_id,version_code,slot,created_by)
           SELECT tenant_id,miniapp_id,id,1043,'stable',81 FROM mp_miniapp.miniapp_version
             WHERE miniapp_id='{app}' AND version_name='Batch bare';
         INSERT INTO mp_release.miniapp_host_binding(tenant_id,miniapp_id,host_app_id,state)
           VALUES ('{tenant}','{app}','{host}','approved');"
    )).unwrap();
    host
}

/// Publishes all three native fixture indices using the real source projections.
async fn publish_fixture_indices(
    index: &SearchClient,
    db: &mut PgConnection,
    tenant: Uuid,
) -> Vec<String> {
    let locales = ["zh-CN", "en-US", "ja-JP"].map(str::to_owned);
    let mut indices = Vec::new();
    for kind in [IndexKind::MiniApps, IndexKind::Versions, IndexKind::Orgs] {
        let keys: Vec<_> = projection::rebuild_keys(db, tenant, kind, None, 100)
            .unwrap()
            .into_iter()
            .map(|row| ProjectionKey {
                tenant_id: tenant,
                doc_id: row.doc_id,
            })
            .collect();
        let changes: Vec<_> = match kind {
            IndexKind::MiniApps => projection::miniapps(db, &keys)
                .unwrap()
                .into_iter()
                .map(|source| {
                    DocBuilder::miniapp(source.row, &source.translations, &locales, 1).unwrap()
                })
                .collect(),
            IndexKind::Versions => projection::versions(db, &keys)
                .unwrap()
                .into_iter()
                .map(|row| DocBuilder::version(row, 1).unwrap())
                .collect(),
            IndexKind::Orgs => projection::orgs(db, &keys)
                .unwrap()
                .into_iter()
                .map(|row| DocBuilder::org(row, 1).unwrap())
                .collect(),
        };
        let documents = changes
            .into_iter()
            .filter_map(|change| match change {
                DocumentChange::Upsert { document, .. } => Some(document),
                DocumentChange::Delete { .. } => None,
            })
            .collect();
        let schema = projection_schema(kind, INDEX_PREFIX, tenant, 0, &locales).unwrap();
        index.create_index(&schema).await.unwrap();
        index.add_documents(&schema.name, documents).await.unwrap();
        index
            .swap_alias(&kind.alias(INDEX_PREFIX, tenant), &schema.name)
            .await
            .unwrap();
        indices.push(schema.name);
    }
    indices
}

/// Logs in through both real entry points so the scope originates from current roles and memberships.
async fn console_tokens(client: &reqwest::Client, origin: &str) -> [String; 2] {
    let developer = post(
        client,
        origin,
        "dev/auth/login",
        None,
        json!({"username":"dev@fixture.invalid","password":PASSWORD,"captcha":"fixture-accepted"}),
        StatusCode::OK,
        0,
    )
    .await;
    let tenant = post(
        client,
        origin,
        "tenant/auth/login",
        None,
        json!({"username":"fixture-staff","password":PASSWORD}),
        StatusCode::OK,
        0,
    )
    .await;
    [developer, tenant].map(|session| session["access_token"].as_str().unwrap().to_owned())
}

const PROBES: [(&str, &str, usize, &str, usize, usize); 3] = [
    ("dev", "versions", 0, "version_id", 25, 24),
    ("tenant", "versions", 1, "version_id", 26, 24),
    ("tenant", "orgs", 1, "org_id", 24, 1),
];

/// Verifies the indexed result shape and authorized totals on all three console requests.
async fn assert_index_pages(client: &reqwest::Client, origin: &str, tokens: &[String; 2]) {
    for (surface, kind, token, reference, total, _) in PROBES {
        let (status, body) = get_console(
            client,
            origin,
            &format!("{surface}/search?q=Batch&type={kind}&page_size=50"),
            &tokens[token],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{surface}/{kind}: {body}");
        assert_eq!(body["data"]["fallback"], false, "{surface}/{kind}: {body}");
        assert_eq!(body["pagination"]["total"], total);
        assert_eq!(references(&body, reference).len(), total);
    }
}

/// Verifies capped, disjoint SQL pages and literal wildcard queries during either fallback path.
async fn assert_fallback_pages(client: &reqwest::Client, origin: &str, tokens: &[String; 2]) {
    for (surface, kind, token, reference, total, literal_total) in PROBES {
        let mut pages = BTreeSet::new();
        for page in [1, 2] {
            let (status, body) = get_console(
                client,
                origin,
                &format!("{surface}/search?q=Batch&type={kind}&page_size=50&page={page}"),
                &tokens[token],
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{surface}/{kind}: {body}");
            assert_eq!(body["data"]["fallback"], true);
            assert_eq!(body["pagination"]["total"], total);
            assert_eq!(body["pagination"]["page_size"], 20);
            assert_eq!(body["pagination"]["page"], page);
            let ids = references(&body, reference);
            assert_eq!(ids.len(), if page == 1 { 20 } else { total - 20 });
            assert!(pages.is_disjoint(&ids));
            pages.extend(ids);
        }
        assert_eq!(pages.len(), total);

        let (status, literal) = get_console(
            client,
            origin,
            &format!("{surface}/search?q=%25%5F%5C&type={kind}&page_size=50"),
            &tokens[token],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{surface}/{kind}: {literal}");
        assert_eq!(literal["data"]["fallback"], true);
        assert_eq!(literal["pagination"]["total"], literal_total);
        assert!(references(&literal, reference).is_subset(&pages));
    }
}

/// Reads public result identifiers and rejects duplicate or private fields on a page.
fn references(body: &Value, reference: &str) -> BTreeSet<String> {
    let items = body["data"]["items"].as_array().unwrap();
    let mut ids = BTreeSet::new();
    for item in items {
        let reference_value = item[reference].as_str().unwrap();
        let public = if reference == "org_id" {
            PublicIdKind::DeveloperOrg
        } else {
            PublicIdKind::Version
        };
        assert!(public.decode(reference_value).is_some());
        assert!(ids.insert(reference_value.to_owned()));
        assert!(item.get("tenant_id").is_none());
        assert!(item.get("description").is_none());
    }
    ids
}

/// Exercise the actual signed distribution method in the same runtime as the console calls.
async fn assert_dist(
    client: &reqwest::Client,
    origin: &str,
    host: &str,
    signing_key: &[u8; 32],
    phase: &str,
    expected_code: u32,
) {
    let response = client
        .get(search_url_for(
            origin,
            host,
            signing_key,
            &[("q", "Batch"), ("probe", phase)],
        ))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["code"], expected_code, "{phase}: {status} {body}");
    match expected_code {
        0 => {
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["data"]["items"][0]["versionCode"], 1043);
        }
        3500 => assert_eq!(status, StatusCode::NOT_FOUND),
        _ => assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE),
    }
}

/// Checks real counter deltas and rejects labels outside the configured engine and surfaces.
async fn assert_metrics(
    client: &reqwest::Client,
    origin: &str,
    engine: &str,
    indexed: u32,
    fallback: u32,
    dist: u32,
) {
    let metrics = client
        .get(format!("{origin}/metrics"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    let actual: BTreeSet<_> = metrics
        .lines()
        .filter(|line| line.starts_with("mp_search_queries_total{"))
        .map(str::to_owned)
        .collect();
    let expected: BTreeSet<_> = [("console", false, indexed), ("console", true, fallback), ("dist", false, dist)].into_iter()
        .filter(|(_, _, count)| *count > 0)
        .map(|(surface, fallback, count)| format!(r#"mp_search_queries_total{{surface="{surface}",engine="{engine}",fallback="{fallback}"}} {count}"#))
        .collect();
    assert_eq!(actual, expected);
}
