//! Retained release history and in-place candidate promotion through the production console.

use super::*;
use mp_miniapp::distribution::select_manifest_slot;
use mp_server::repository::diesel_impl::release_snapshot::load_release_snapshot;

/// Reads a page through the authenticated developer API.
async fn history(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    params: &[(&str, &str)],
) -> (StatusCode, Value) {
    let response = client
        .get(url)
        .bearer_auth(token)
        .query(params)
        .send()
        .await
        .unwrap();
    (response.status(), response.json().await.unwrap())
}

/// Reads a timeline only through HTTP and checks stable continuation across timestamp ties.
async fn assert_tied_pages(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    newest: &str,
    oldest: &str,
) {
    let (status, first) = history(client, url, token, &[("limit", "1")]).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let first = &first["data"];
    assert_eq!(first["releases"][0]["release_ref"], newest.max(oldest));
    assert_eq!(first["events"][0]["release_ref"], newest);
    let releases = first["next_release_cursor"].as_str().unwrap();
    let events = first["next_event_cursor"].as_str().unwrap();
    let (_, second) = history(
        client,
        url,
        token,
        &[
            ("limit", "1"),
            ("release_cursor", releases),
            ("event_cursor", events),
        ],
    )
    .await;
    assert_eq!(second["code"], 0, "{second}");
    assert_eq!(
        second["data"]["releases"][0]["release_ref"],
        newest.min(oldest)
    );
    assert_eq!(second["data"]["events"][0]["release_ref"], oldest);
    assert!(second["data"].get("next_release_cursor").is_none());
    assert!(second["data"].get("next_event_cursor").is_none());
    let (_, misuse) = history(client, url, token, &[("event_cursor", releases)]).await;
    assert_eq!(misuse["code"], 1004, "{misuse}");
}

/// Verifies that only the two genuine rollout transitions produce downstream writes.
fn assert_durable_rollout(db: &mut PgConnection, tenant: Uuid, app: Uuid, candidate_code: i64) {
    #[derive(QueryableByName)]
    struct Receipt {
        #[diesel(sql_type = Bool)]
        valid: bool,
    }
    let row = diesel::sql_query(
        "SELECT (
           (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2)=2 AND
           (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2
             AND version_code=$3 AND slot='stable' AND state='active' AND ratio=100)=1 AND
           (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2
             AND version_code<>$3 AND slot='stable' AND state='superseded')=1 AND
           (SELECT count(*) FROM mp_release.release_event WHERE tenant_id=$1 AND miniapp_id=$2 AND kind='rollout')=1 AND
           (SELECT count(*) FROM mp_release.release_event WHERE tenant_id=$1 AND miniapp_id=$2 AND kind='full')=2 AND
           (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND action='dev.releases.rollout')=2 AND
           (SELECT count(*) FROM mp_analytics.analytics_outbox WHERE tenant_id=$1 AND event='ReleaseRollout')=2 AND
           (SELECT count(*) FROM mp_search.search_outbox WHERE tenant_id=$1 AND index='miniapps')=3 AND
           (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id=$1 AND event='release.published')=3
        ) AS valid",
    )
    .bind::<SqlUuid, _>(tenant).bind::<SqlUuid, _>(app).bind::<BigInt, _>(candidate_code)
    .get_result::<Receipt>(db).unwrap();
    assert!(
        row.valid,
        "only genuine rollout changes should produce durable effects"
    );
}

/// Lists simultaneous events as a Viewer and promotes the original candidate as an Admin.
#[actix_web::test]
async fn should_page_release_history_and_promote_the_same_candidate() {
    let (database_url, mut db, tenant) = fixture();
    let org = Uuid::now_v7();
    let other_org = Uuid::now_v7();
    let app = Uuid::now_v7();
    let other_app = Uuid::now_v7();
    let host = Uuid::now_v7();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let other_ref = PublicIdKind::MiniApp.encode(other_app.as_u128());
    let writer_url = reqwest::Url::parse(&database_url).unwrap();
    let writer = writer_url.username();
    db.batch_execute(&format!(
        "GRANT mp_release_app,mp_dist_app TO {writer};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:81','developer_account','{tenant}');
         INSERT INTO mp_saas.tenant_plan (name,is_default) VALUES ('Rollout test',true);
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state) VALUES
            ('{org}','{tenant}','rollout-org','Rollout',81,'active'),
            ('{other_org}','{tenant}','unrelated-org','Unrelated',81,'active');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role) VALUES ('{org}',81,'admin');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state,revision) VALUES
            ('{app}','{tenant}','{org}','{app_ref}','Rollout app','active',1),
            ('{other_app}','{tenant}','{other_org}','{other_ref}','Unrelated app','active',1);
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
            VALUES ('{host}','{tenant}','rollout-host','Rollout host',ARRAY['ios']);
         INSERT INTO mp_release.miniapp_host_binding (tenant_id,miniapp_id,host_app_id,state)
            VALUES ('{tenant}','{app}','{host}','approved');
         INSERT INTO mp_auth.oauth_client(tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events)
            VALUES ('{tenant}','{app}','production','rollout-webhook','https://fixture.invalid/rollout',ARRAY['release.published']);"
    )).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (stable, _) = seed_version(&mut db, directory.path(), tenant, app, "1.0.0");
    let (candidate, object) = seed_version(&mut db, directory.path(), tenant, app, "1.1.0");
    let redis = std::env::var("MP_TEST_REDIS_URL").unwrap();
    let prefix = format!("rollout-{tenant}");
    let (mut server, captcha, client, origin) = running_console_with_settings(
        &database_url,
        directory.path(),
        &redis,
        &prefix,
        &[("PACKAGE_BUCKET", "private")],
    )
    .await;
    let token = developer_token(&client, &origin).await;
    let app_url = format!("{origin}/api/v1/dev/apps/{app_ref}/releases");
    let (status, first, _) = publish(
        &client,
        &app_url,
        &token,
        Uuid::now_v7(),
        &json!({"version_ref":stable,"ratio":100,"expected_revision":1}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let (status, second, _) = publish(
        &client,
        &app_url,
        &token,
        Uuid::now_v7(),
        &json!({"version_ref":candidate,"ratio":10,"expected_revision":2}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    let stable_ref = first["data"]["release"]["release_ref"].as_str().unwrap();
    let candidate_ref = second["data"]["release"]["release_ref"].as_str().unwrap();
    let candidate_code = second["data"]["release"]["version_code"].as_i64().unwrap();
    let rollout_url = format!("{origin}/api/v1/dev/releases/{candidate_ref}:rollout");
    let mut restricted = PgConnection::establish(&database_url).unwrap();
    let initial = load_release_snapshot(&mut restricted, tenant, app)
        .unwrap()
        .unwrap();
    let hashes = (0_u8..=255).map(|seed| [seed; 32]).collect::<Vec<_>>();
    let initial_audience: Vec<_> = hashes
        .iter()
        .filter(|hash| select_manifest_slot(&initial, hash).unwrap().version_code == candidate_code)
        .collect();
    assert!(!initial_audience.is_empty() && initial_audience.len() < hashes.len());

    db.batch_execute(&format!(
        "UPDATE mp_release.release SET created_at=date_trunc('second',now()) WHERE miniapp_id='{app}';
         UPDATE mp_release.release_event SET created_at=date_trunc('second',now()) WHERE miniapp_id='{app}';
         UPDATE mp_developer.developer_member SET role='viewer' WHERE org_id='{org}' AND user_id=81;"
    )).unwrap();
    assert_tied_pages(&client, &app_url, &token, candidate_ref, stable_ref).await;
    let other_url = format!("{origin}/api/v1/dev/apps/{other_ref}/releases");
    let (_, invisible) = history(&client, &other_url, &token, &[]).await;
    assert_eq!(invisible["code"], 3000, "{invisible}");
    let (_, forbidden, _) = publish(
        &client,
        &rollout_url,
        &token,
        Uuid::now_v7(),
        &json!({"ratio":30}),
    )
    .await;
    assert_eq!(forbidden["code"], 1103, "{forbidden}");
    db.batch_execute(&format!(
        "UPDATE mp_developer.developer_member SET role='admin' WHERE org_id='{org}' AND user_id=81"
    ))
    .unwrap();

    let bytes = fs::read(&object).unwrap();
    fs::write(&object, b"damaged").unwrap();
    let (_, blocked, _) = publish(
        &client,
        &rollout_url,
        &token,
        Uuid::now_v7(),
        &json!({"ratio":30}),
    )
    .await;
    assert_eq!(blocked["code"], 3300, "{blocked}");
    assert_eq!(gate_names(&blocked), ["package_integrity"]);
    fs::write(&object, bytes).unwrap();

    let request = Uuid::now_v7();
    let thirty = json!({"ratio":30});
    let (status, expanded, replay) = publish(&client, &rollout_url, &token, request, &thirty).await;
    assert_eq!((status, replay), (StatusCode::OK, false), "{expanded}");
    assert_eq!(expanded["data"]["release"]["ratio"], 30);
    assert_eq!(expanded["data"]["release"]["release_ref"], candidate_ref);
    assert_eq!(expanded["data"]["release"]["version_code"], candidate_code);
    assert_eq!(
        publish(&client, &rollout_url, &token, request, &thirty).await,
        (StatusCode::OK, expanded.clone(), true)
    );
    assert_eq!(
        publish(&client, &rollout_url, &token, Uuid::now_v7(), &thirty).await,
        (StatusCode::OK, expanded, false)
    );
    let (_, shrink, _) = publish(
        &client,
        &rollout_url,
        &token,
        Uuid::now_v7(),
        &json!({"ratio":29}),
    )
    .await;
    assert_eq!(shrink["code"], 3303, "{shrink}");
    let enlarged = load_release_snapshot(&mut restricted, tenant, app)
        .unwrap()
        .unwrap();
    assert!(initial_audience
        .iter()
        .all(|hash| select_manifest_slot(&enlarged, hash).unwrap().version_code == candidate_code));
    assert!(
        hashes
            .iter()
            .filter(
                |hash| select_manifest_slot(&enlarged, hash).unwrap().version_code
                    == candidate_code
            )
            .count()
            > initial_audience.len()
    );
    let full_request = Uuid::now_v7();
    let full = json!({"ratio":100});
    let (status, promoted, _) = publish(&client, &rollout_url, &token, full_request, &full).await;
    assert_eq!(status, StatusCode::OK, "{promoted}");
    assert_eq!(promoted["data"]["release"]["release_ref"], candidate_ref);
    assert_eq!(promoted["data"]["release"]["version_code"], candidate_code);
    assert_eq!(promoted["data"]["release"]["slot"], "stable");
    assert_eq!(promoted["data"]["revision"], 5);
    assert_eq!(
        publish(&client, &rollout_url, &token, full_request, &full).await,
        (StatusCode::OK, promoted, true)
    );
    assert_durable_rollout(&mut db, tenant, app, candidate_code);
    let promoted_snapshot = load_release_snapshot(&mut restricted, tenant, app)
        .unwrap()
        .unwrap();
    assert!(hashes
        .iter()
        .all(|hash| select_manifest_slot(&promoted_snapshot, hash)
            .unwrap()
            .version_code
            == candidate_code));
    server.kill().await.unwrap();
    captcha.stop(true).await;
}
