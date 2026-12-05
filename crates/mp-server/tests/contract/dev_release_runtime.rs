//! The release endpoint is exercised through the real console API process.

use super::*;
use mp_infra::cache::{CacheClient, CacheKeyspace};
use mp_kernel::ids::PublicIdKind;
use sha2::{Digest, Sha256};

/// Runs the catalog publish command with its ordinary request-ID idempotency contract.
async fn publish(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    request: Uuid,
    payload: &Value,
) -> (StatusCode, Value, bool) {
    let response = client
        .post(url)
        .bearer_auth(token)
        .header("x-request-id", request.to_string())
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

/// Logs in as the fixture's real developer and satisfies the required TOTP enrollment.
async fn developer_token(client: &reqwest::Client, origin: &str) -> String {
    let login = post(
        client,
        origin,
        "dev/auth/login",
        None,
        json!({"username":"dev@fixture.invalid","password":PASSWORD,"captcha":"fixture-accepted"}),
        StatusCode::OK,
        0,
    )
    .await;
    let restricted = login["access_token"].as_str().unwrap();
    let enrollment = post(
        client,
        origin,
        "dev/auth/mfa:enroll",
        Some(restricted),
        json!({}),
        StatusCode::OK,
        0,
    )
    .await;
    post(
        client,
        origin,
        "dev/auth/mfa:verify",
        Some(restricted),
        json!({"challenge_id": enrollment["challenge_id"],
               "totp": enrollment_totp(enrollment["otpauth_uri"].as_str().unwrap(), 0)}),
        StatusCode::OK,
        0,
    )
    .await["access_token"]
        .as_str()
        .unwrap()
        .into()
}

/// Writes an approved version and a real object in the process's configured local storage bucket.
fn seed_version(
    db: &mut PgConnection,
    directory: &Path,
    tenant: Uuid,
    app: Uuid,
    name: &str,
) -> (String, std::path::PathBuf) {
    let version = Uuid::now_v7();
    let artifact = Uuid::now_v7();
    let key = mp_server::storage::ObjectKey::package(tenant, app, version);
    let path = directory
        .join("uploads/private")
        .join(mp_server::storage::utils::generate_hash_path(key.as_str()));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = b"reviewed package bytes";
    fs::write(&path, bytes).unwrap();
    let digest = hex::encode(Sha256::digest(bytes));
    db.batch_execute(&format!(
        "INSERT INTO mp_miniapp.package_artifact
           (id,tenant_id,miniapp_id,storage_key,sha256,size_bytes,main_size_bytes,file_count,app_config,pages,uploaded_by)
         VALUES ('{artifact}','{tenant}','{app}','{}',decode('{digest}','hex'),{},{},1,'{{}}',ARRAY['pages/index'],81);
         INSERT INTO mp_miniapp.miniapp_version
           (id,tenant_id,miniapp_id,version_name,package_id,state,submitted_by)
         VALUES ('{version}','{tenant}','{app}','{name}','{artifact}','approved',81);",
        key.as_str(), bytes.len(), bytes.len(),
    )).unwrap();
    (PublicIdKind::Version.encode(version.as_u128()), path)
}

/// Reads the immutable publication outcomes without waiting for any worker.
fn assert_committed(db: &mut PgConnection, tenant: Uuid, app: Uuid, code: i64, app_ref: &str) {
    #[derive(QueryableByName)]
    struct Receipt {
        #[diesel(sql_type = Bool)]
        committed: bool,
    }
    let receipt = diesel::sql_query(
        "SELECT (
            (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2 AND slot='stable' AND state='active' AND version_code=$3)=1
            AND (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2 AND slot='candidate' AND state='superseded')=1
            AND (SELECT count(*) FROM mp_miniapp.miniapp_version WHERE tenant_id=$1 AND miniapp_id=$2 AND state='online')=1
            AND (SELECT count(*) FROM mp_miniapp.miniapp_version WHERE tenant_id=$1 AND miniapp_id=$2 AND state='superseded')=1
            AND (SELECT count(*) FROM mp_release.release_event WHERE tenant_id=$1 AND miniapp_id=$2)=2
            AND (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND resource_ref=$4 AND action='dev.releases.create')=2
            AND (SELECT count(*) FROM mp_search.search_outbox WHERE tenant_id=$1 AND doc_id=$2::text)=2
            AND (SELECT count(*) FROM mp_analytics.analytics_outbox WHERE tenant_id=$1 AND event='ReleaseCreated')=2
            AND (SELECT count(DISTINCT event_id) FROM mp_notify.webhook_delivery WHERE tenant_id=$1 AND event='release.published')=4
            AND (SELECT count(*) FROM mp_notify.inbox_item WHERE tenant_id=$1 AND kind='release.published')=2
            AND (SELECT listing='listed' AND revision=6 FROM mp_miniapp.miniapp WHERE id=$2)
        ) AS committed",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<BigInt, _>(code)
    .bind::<Text, _>(app_ref)
    .get_result::<Receipt>(db).unwrap();
    assert!(
        receipt.committed,
        "HTTP success must commit slots, revision and all effects"
    );
}

/// Creates a grey release, supersedes it at full rollout, replays safely and checks rejection paths.
#[actix_web::test]
async fn should_publish_and_replay_releases_only_for_the_owning_org() {
    let (database_url, mut db, tenant) = fixture();
    let app = Uuid::now_v7();
    let org = Uuid::now_v7();
    let other_org = Uuid::now_v7();
    let host = Uuid::now_v7();
    let plan = Uuid::now_v7();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let other_app = PublicIdKind::MiniApp.encode(Uuid::now_v7().as_u128());
    let foreign_tenant = Uuid::now_v7();
    let foreign_org = Uuid::now_v7();
    let foreign_app = PublicIdKind::MiniApp.encode(Uuid::now_v7().as_u128());
    let writer_url = reqwest::Url::parse(&database_url).unwrap();
    let writer = writer_url.username();
    db.batch_execute(&format!(
        "GRANT mp_release_app TO {writer};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:81','developer_account','{tenant}');
         INSERT INTO public.tenants (id,name,domain) VALUES ('{foreign_tenant}','Foreign','foreign.release.invalid');
         INSERT INTO mp_saas.tenant_plan (id,name,is_default,storage_quota_gb) VALUES ('{plan}','Release test',true,1);
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state) VALUES
            ('{org}','{tenant}','release-org','Release',81,'active'),
            ('{other_org}','{tenant}','other-org','Other',81,'active'),
            ('{foreign_org}','{foreign_tenant}','foreign-org','Foreign',81,'active');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role) VALUES ('{org}',81,'owner');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state,revision) VALUES
            ('{app}','{tenant}','{org}','{app_ref}','Release app','active',4);
         INSERT INTO mp_miniapp.miniapp (tenant_id,org_id,app_id,name,state) VALUES
            ('{tenant}','{other_org}','{other_app}','Other app','active'),
            ('{foreign_tenant}','{foreign_org}','{foreign_app}','Foreign app','active');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
            VALUES ('{host}','{tenant}','release-host','Release host',ARRAY['web']);
         INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events)
            VALUES ('{tenant}','{app}','production','release-webhook-1','https://fixture.invalid/one',ARRAY['release.published']),
                   ('{tenant}','{app}','sandbox','release-webhook-2','https://fixture.invalid/two',ARRAY['release.published']);"
    )).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (candidate, object) = seed_version(&mut db, directory.path(), tenant, app, "1.0.0");
    let (stable, _) = seed_version(&mut db, directory.path(), tenant, app, "1.0.1");
    assert_quota_scope(&database_url, tenant, foreign_tenant);
    let redis = std::env::var("MP_TEST_REDIS_URL").expect("disposable Redis fixture");
    let prefix = format!("dev-release-{}", Uuid::new_v4().simple());
    let (mut server, captcha, client, origin) = running_console_with_settings(
        &database_url,
        directory.path(),
        &redis,
        &prefix,
        &[("PACKAGE_BUCKET", "private")],
    )
    .await;
    let token = developer_token(&client, &origin).await;
    let url = format!("{origin}/api/v1/dev/apps/{app_ref}/releases");
    let gray = json!({"version_ref":candidate,"ratio":25,"expected_revision":4});
    let nonce = Uuid::now_v7();

    for denied in [other_app, foreign_app] {
        let denied_url = format!("{origin}/api/v1/dev/apps/{denied}/releases");
        let (_, body, _) = publish(&client, &denied_url, &token, Uuid::now_v7(), &gray).await;
        assert_eq!(body["code"], 3000, "{body}");
    }

    let original = fs::read(&object).unwrap();
    fs::write(&object, b"changed").unwrap();
    let (_, missing_host, _) = publish(&client, &url, &token, nonce, &gray).await;
    assert_eq!(missing_host["code"], 3003, "{missing_host}");
    assert_eq!(
        missing_host["details"]["gates"],
        json!([
            {"gate":"host_binding", "detail":"an approved host binding is required"},
            {"gate":"package_integrity", "detail":"package length or digest could not be verified"}
        ])
    );
    db.batch_execute(&format!(
        "INSERT INTO mp_release.miniapp_host_binding (tenant_id,miniapp_id,host_app_id,state)
         VALUES ('{tenant}','{app}','{host}','approved');"
    ))
    .unwrap();
    let (_, corrupt, _) = publish(&client, &url, &token, nonce, &gray).await;
    assert_eq!(corrupt["code"], 3300, "{corrupt}");
    assert_eq!(corrupt["details"]["gates"][0]["gate"], "package_integrity");
    fs::write(&object, original).unwrap();

    let small_plan = Uuid::now_v7();
    let version = Uuid::from_u128(PublicIdKind::Version.decode(&candidate).unwrap());
    db.batch_execute(&format!(
        "INSERT INTO mp_saas.tenant_plan(id,name,storage_quota_gb) VALUES ('{small_plan}','Explicit plan',0);
         UPDATE public.tenants SET plan_id='{small_plan}' WHERE id='{tenant}';
         UPDATE mp_miniapp.miniapp SET min_dimina_version='invalid' WHERE id='{app}';
         UPDATE mp_miniapp.miniapp_version SET state='dev', declared_scopes=ARRAY['openid'],
            declared_capabilities=ARRAY['file'] WHERE id='{version}';"
    )).unwrap();
    let (_, gates, _) = publish(&client, &url, &token, nonce, &gray).await;
    assert_eq!(gates["code"], 3300, "{gates}");
    assert_eq!(
        gate_names(&gates),
        [
            "version_approved",
            "capabilities_approved",
            "min_dimina",
            "quota"
        ]
    );
    db.batch_execute(&format!(
        "UPDATE public.tenants SET plan_id=NULL WHERE id='{tenant}';
         UPDATE mp_miniapp.miniapp SET min_dimina_version='1.2.0', approved_scopes=ARRAY['openid'],
            capabilities='[\"file\"]' WHERE id='{app}';
         UPDATE mp_miniapp.miniapp_version SET state='approved' WHERE id='{version}';
         INSERT INTO mp_saas.quota_usage(tenant_id,quota,period,used)
            VALUES ('{tenant}','storage_bytes','1970-01-01',1073741825);"
    ))
    .unwrap();
    let (_, ledger, _) = publish(&client, &url, &token, nonce, &gray).await;
    assert_eq!(ledger["code"], 3300, "{ledger}");
    assert_eq!(gate_names(&ledger), ["quota"]);
    db.batch_execute(&format!(
        "DELETE FROM mp_saas.quota_usage WHERE tenant_id='{tenant}'"
    ))
    .unwrap();

    let (status, first, replay) = publish(&client, &url, &token, nonce, &gray).await;
    assert_eq!((status, replay), (StatusCode::OK, false), "{first}");
    assert_eq!(first["data"]["release"]["slot"], "candidate");
    assert!(PublicIdKind::Release
        .decode(first["data"]["release"]["release_ref"].as_str().unwrap())
        .is_some());
    assert_eq!(
        publish(&client, &url, &token, nonce, &gray).await,
        (StatusCode::OK, first.clone(), true)
    );

    db.batch_execute(&format!("UPDATE mp_developer.developer_member SET role='viewer' WHERE org_id='{org}' AND user_id=81")).unwrap();
    let (_, rejected, replay) = publish(&client, &url, &token, nonce, &gray).await;
    assert_eq!(
        (rejected["code"].as_u64(), replay),
        (Some(1103), false),
        "{rejected}"
    );
    db.batch_execute(&format!(
        "UPDATE mp_developer.developer_member SET role='admin' WHERE org_id='{org}' AND user_id=81"
    ))
    .unwrap();

    let (_, stale, _) = publish(&client, &url, &token, Uuid::now_v7(), &gray).await;
    assert_eq!(stale["code"], 3901, "{stale}");
    assert_eq!(stale["details"]["current_revision"], 5);
    let reduced = json!({"version_ref":stable,"ratio":20,"expected_revision":5});
    let (_, invalid, _) = publish(&client, &url, &token, Uuid::now_v7(), &reduced).await;
    assert_eq!(invalid["code"], 3303, "{invalid}");

    let full = json!({"version_ref":stable,"ratio":100,"expected_revision":5});
    let cache = CacheClient::open(
        &redis,
        CacheKeyspace::new("development", Some(&prefix)).unwrap(),
    )
    .unwrap();
    let snapshot_key = format!("mp:{tenant}:manifest:{app}");
    let mut cache = cache.connect().await.unwrap();
    cache
        .set(&snapshot_key, b"stale fixture", Some(30))
        .await
        .unwrap();
    db.batch_execute(
        "ALTER TABLE mp_notify.inbox_item ADD CONSTRAINT reject_release_fixture
        CHECK(kind <> 'release.published') NOT VALID",
    )
    .unwrap();
    let (_, rolled_back, _) = publish(&client, &url, &token, Uuid::now_v7(), &full).await;
    assert_eq!(
        rolled_back["code"],
        mp_server::errors::ErrorCode::General as i32,
        "{rolled_back}"
    );
    assert_eq!(
        cache
            .get::<Option<Vec<u8>>>(&snapshot_key)
            .await
            .unwrap()
            .as_deref(),
        Some(b"stale fixture".as_slice())
    );
    db.batch_execute("ALTER TABLE mp_notify.inbox_item DROP CONSTRAINT reject_release_fixture")
        .unwrap();
    let (left, right) = tokio::join!(
        publish(&client, &url, &token, Uuid::now_v7(), &full),
        publish(&client, &url, &token, Uuid::now_v7(), &full),
    );
    let (winner, loser) = if left.0 == StatusCode::OK {
        (left, right)
    } else {
        (right, left)
    };
    assert_eq!(winner.0, StatusCode::OK, "{winner:?}");
    assert_eq!(loser.1["code"], 3901, "{loser:?}");
    assert_eq!(winner.1["data"]["release"]["slot"], "stable");
    let code = winner.1["data"]["release"]["version_code"]
        .as_i64()
        .unwrap();
    assert!(code > first["data"]["release"]["version_code"].as_i64().unwrap());
    assert!(cache
        .get::<Option<Vec<u8>>>(&snapshot_key)
        .await
        .unwrap()
        .is_none());
    assert_committed(&mut db, tenant, app, code, &app_ref);
    server.kill().await.unwrap();
    captcha.stop(true).await;
}

/// Extracts the stable gate identifiers from a release rejection.
fn gate_names(body: &Value) -> Vec<&str> {
    body["details"]["gates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gate| gate["gate"].as_str().unwrap())
        .collect()
}

/// The release role sees a yes/no quota result scoped to the bound tenant.
fn assert_quota_scope(database_url: &str, tenant: Uuid, other_tenant: Uuid) {
    #[derive(QueryableByName)]
    struct Scope {
        #[diesel(sql_type = Bool)]
        scoped: bool,
    }
    let mut conn = PgConnection::establish(database_url).unwrap();
    conn.batch_execute(&format!(
        "BEGIN; SET LOCAL ROLE mp_release_app; SET LOCAL ab.tenant_id='{tenant}';"
    ))
    .unwrap();
    let quota = diesel::sql_query(
        "SELECT (mp_release.storage_quota_allows($1) IS TRUE
                 AND mp_release.storage_quota_allows($2) IS NULL) AS scoped",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(other_tenant)
    .get_result::<Scope>(&mut conn)
    .unwrap();
    assert!(quota.scoped);
    assert!(conn
        .batch_execute("SELECT storage_quota_gb FROM mp_saas.tenant_plan")
        .is_err());
    conn.batch_execute("ROLLBACK").unwrap();
}

#[cfg(all(feature = "search-typesense", feature = "search-meilisearch"))]
#[path = "dev_release_sa01.rs"]
mod sa01;

#[path = "dev_release_history_rollout.rs"]
mod history_rollout;

#[path = "dev_release_full_cycle.rs"]
mod full_cycle;
