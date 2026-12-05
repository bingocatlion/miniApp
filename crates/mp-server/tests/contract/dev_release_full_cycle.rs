//! Full developer release lifecycle against the authenticated PostgreSQL-backed API.

use super::*;
use mp_miniapp::distribution::{select_manifest_slot, ListingState};
use mp_server::repository::diesel_impl::release_snapshot::load_release_snapshot;

/// Checks that every committed mutation produced exactly its intended durable effects.
fn assert_effects(db: &mut PgConnection, tenant: Uuid, app: Uuid) {
    #[derive(QueryableByName)]
    struct Receipt {
        #[diesel(sql_type = Bool)]
        valid: bool,
    }
    let row = diesel::sql_query(
        "SELECT (
           (SELECT count(*) FROM mp_release.release_event WHERE tenant_id=$1 AND miniapp_id=$2 AND kind='rollback')=3
           AND (SELECT count(*) FROM mp_release.release_event WHERE tenant_id=$1 AND miniapp_id=$2 AND kind='relist')=1
           AND (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND action='dev.releases.rollback')=3
           AND (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND action='dev.apps.relist')=1
           AND (SELECT count(*) FROM mp_search.search_outbox WHERE tenant_id=$1 AND index='miniapps')=8
           AND (SELECT count(*) FROM mp_analytics.analytics_outbox WHERE tenant_id=$1 AND event='ReleaseRolledBack')=3
           AND (SELECT count(*) FROM mp_analytics.analytics_outbox WHERE tenant_id=$1 AND event='ListingChanged')=2
           AND (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id=$1 AND event='release.rolled_back')=3
           AND (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id=$1 AND event='app.listing_changed')=2
           AND (SELECT count(*) FROM mp_notify.inbox_item WHERE tenant_id=$1 AND kind='release.rolled_back' AND surface='tenant' AND recipient_user_id=83)=3
           AND (SELECT count(*) FROM mp_notify.inbox_item WHERE tenant_id=$1 AND kind='app.listing_changed' AND surface='dev')=2
           AND (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2 AND state='active' AND slot='stable')=1
           AND (SELECT count(*) FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2 AND state='active' AND slot='candidate')=0
           AND (SELECT listing_reason IS NULL FROM mp_miniapp.miniapp WHERE tenant_id=$1 AND id=$2)
        ) AS valid",
    ).bind::<SqlUuid,_>(tenant).bind::<SqlUuid,_>(app).get_result::<Receipt>(db).unwrap();
    assert!(row.valid);
}

/// Checks that relisting restored the version states associated with their active slots.
fn assert_relisted(db: &mut PgConnection, tenant: Uuid, app: Uuid) {
    #[derive(QueryableByName)]
    struct Receipt {
        #[diesel(sql_type = Bool)]
        valid: bool,
    }
    let receipt = diesel::sql_query(
        "SELECT (count(*)=2 AND bool_and(v.state=CASE r.slot WHEN 'stable' THEN 'online' ELSE 'gray' END)) AS valid
         FROM mp_release.release r JOIN mp_miniapp.miniapp_version v
           ON v.tenant_id=r.tenant_id AND v.miniapp_id=r.miniapp_id AND v.id=r.version_id
         WHERE r.tenant_id=$1 AND r.miniapp_id=$2 AND r.state='active'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .get_result::<Receipt>(db)
    .unwrap();
    assert!(
        receipt.valid,
        "relisting must restore stable and candidate version states"
    );
}

/// Exercises all six public routes, including a rollback to the historical stable slot.
#[actix_web::test]
async fn should_restore_original_slots_and_rollback_with_a_new_version_code() {
    let (database_url, mut db, tenant) = fixture();
    let org = Uuid::now_v7();
    let app = Uuid::now_v7();
    let other = Uuid::now_v7();
    let host = Uuid::now_v7();
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
    let other_ref = PublicIdKind::MiniApp.encode(other.as_u128());
    let writer_url = reqwest::Url::parse(&database_url).unwrap();
    let writer = writer_url.username();
    db.batch_execute(&format!(
        "GRANT mp_release_app,mp_dist_app TO {writer};
         INSERT INTO public.casbin_rule (ptype,v0,v1,v2) VALUES ('g','u:81','developer_account','{tenant}'),
                                                              ('g','u:83','tenant_admin','{tenant}');
         INSERT INTO mp_saas.tenant_plan(name,is_default) VALUES ('Release lifecycle',true);
         INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state)
            VALUES ('{org}','{tenant}','release-cycle-org','Release cycle',81,'active');
         INSERT INTO mp_developer.developer_member (org_id,user_id,role) VALUES ('{org}',81,'admin');
         INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name,state,revision) VALUES
            ('{app}','{tenant}','{org}','{app_ref}','Release cycle app','active',1),
            ('{other}','{tenant}','{org}','{other_ref}','Separate app','active',1);
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
            VALUES ('{host}','{tenant}','release-cycle-host','Release cycle host',ARRAY['ios']);
         INSERT INTO mp_release.miniapp_host_binding(tenant_id,miniapp_id,host_app_id,state)
            VALUES ('{tenant}','{app}','{host}','approved');
         INSERT INTO mp_auth.oauth_client(tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events)
            VALUES ('{tenant}','{app}','production','release-cycle-webhook','https://fixture.invalid/one',
                    ARRAY['release.rolled_back','app.listing_changed']);"
    )).unwrap();

    let directory = tempfile::tempdir().unwrap();
    let (first, object) = seed_version(&mut db, directory.path(), tenant, app, "1.0.0");
    let (gray, _) = seed_version(&mut db, directory.path(), tenant, app, "1.1.0");
    let (next, _) = seed_version(&mut db, directory.path(), tenant, app, "1.2.0");
    let (wrong, _) = seed_version(&mut db, directory.path(), tenant, other, "1.0.0");
    let wrong_id = Uuid::from_u128(PublicIdKind::Version.decode(&wrong).unwrap());
    db.batch_execute(&format!(
        "UPDATE mp_miniapp.miniapp_version SET state='superseded' WHERE id='{wrong_id}'"
    ))
    .unwrap();
    let redis = std::env::var("MP_TEST_REDIS_URL").unwrap();
    let prefix = format!("release-cycle-{tenant}");
    let (mut server, captcha, client, origin) = running_console_with_settings(
        &database_url,
        directory.path(),
        &redis,
        &prefix,
        &[("PACKAGE_BUCKET", "private")],
    )
    .await;
    let token = developer_token(&client, &origin).await;
    let url = format!("{origin}/api/v1/dev/apps/{app_ref}");
    let releases = format!("{url}/releases");
    let rollback = format!("{releases}:rollback");
    let delist = format!("{url}:delist");
    let relist = format!("{url}:relist");

    let (status, initial, _) = publish(
        &client,
        &releases,
        &token,
        Uuid::now_v7(),
        &json!({"version_ref":first,"ratio":100,"expected_revision":1}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{initial}");
    let first_code = initial["data"]["release"]["version_code"].as_i64().unwrap();

    for invalid in [json!({}), json!({"to_version_ref":wrong})] {
        let (_, denied, _) = publish(&client, &rollback, &token, Uuid::now_v7(), &invalid).await;
        assert_eq!(denied["code"], 3300, "{denied}");
        assert_eq!(gate_names(&denied), ["rollback_target"]);
    }
    let (status, candidate, _) = publish(
        &client,
        &releases,
        &token,
        Uuid::now_v7(),
        &json!({"version_ref":gray,"ratio":10,"expected_revision":2}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{candidate}");
    let candidate_code = candidate["data"]["release"]["version_code"]
        .as_i64()
        .unwrap();
    let candidate_ref = candidate["data"]["release"]["release_ref"]
        .as_str()
        .unwrap();
    let rollout = format!("{origin}/api/v1/dev/releases/{candidate_ref}:rollout");
    let (status, expanded, _) = publish(
        &client,
        &rollout,
        &token,
        Uuid::now_v7(),
        &json!({"ratio":30}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{expanded}");

    let (status, paused, _) = publish(
        &client,
        &delist,
        &token,
        Uuid::now_v7(),
        &json!({"reason":"Pause rollout"}),
    )
    .await;
    assert_eq!(
        (status, &paused["data"]["listing"]),
        (StatusCode::OK, &json!("delisted")),
        "{paused}"
    );
    let mut restricted = PgConnection::establish(&database_url).unwrap();
    let paused = load_release_snapshot(&mut restricted, tenant, app)
        .unwrap()
        .unwrap();
    assert_eq!(paused.listing, ListingState::Delisted);
    let (status, blank, _) = publish(
        &client,
        &relist,
        &token,
        Uuid::now_v7(),
        &json!({"reason":" "}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{blank}");
    let request = Uuid::now_v7();
    let reason = json!({"reason":"  Resume rollout  "});
    let (status, restored, _) = publish(&client, &relist, &token, request, &reason).await;
    assert_eq!(
        (status, &restored["data"]["listing"]),
        (StatusCode::OK, &json!("listed")),
        "{restored}"
    );
    assert_eq!(restored["data"]["revision"], 6);
    assert_eq!(
        publish(&client, &relist, &token, request, &reason).await,
        (StatusCode::OK, restored, true)
    );
    let snapshot = load_release_snapshot(&mut restricted, tenant, app)
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            snapshot.stable.unwrap().version_code,
            snapshot.candidate.as_ref().unwrap().version_code
        ),
        (first_code, candidate_code)
    );
    assert_relisted(&mut db, tenant, app);

    let bytes = fs::read(&object).unwrap();
    fs::remove_file(&object).unwrap();
    let (_, missing, _) = publish(&client, &rollback, &token, Uuid::now_v7(), &json!({})).await;
    assert_eq!(missing["code"], 3300, "{missing}");
    assert_eq!(gate_names(&missing), ["package_integrity"]);
    fs::write(&object, bytes).unwrap();
    let request = Uuid::now_v7();
    let (status, gray_reverted, _) = publish(&client, &rollback, &token, request, &json!({})).await;
    assert_eq!(status, StatusCode::OK, "{gray_reverted}");
    assert_eq!(gray_reverted["data"]["release"]["version_ref"], first);
    let reverted_code = gray_reverted["data"]["release"]["version_code"]
        .as_i64()
        .unwrap();
    assert!(reverted_code > candidate_code && reverted_code > first_code);
    assert_eq!(
        publish(&client, &rollback, &token, request, &json!({})).await,
        (StatusCode::OK, gray_reverted, true)
    );
    let current = load_release_snapshot(&mut restricted, tenant, app)
        .unwrap()
        .unwrap();
    assert!(current.candidate.is_none());
    assert_eq!(
        select_manifest_slot(&current, &[17; 32])
            .unwrap()
            .version_code,
        reverted_code
    );

    let (status, launched, _) = publish(
        &client,
        &releases,
        &token,
        Uuid::now_v7(),
        &json!({"version_ref":next,"ratio":100,"expected_revision":7}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{launched}");
    let new_code = launched["data"]["release"]["version_code"]
        .as_i64()
        .unwrap();
    for forced in ["tenant_offline", "platform_offline"] {
        db.batch_execute(&format!(
            "UPDATE mp_miniapp.miniapp SET listing='{forced}' WHERE id='{app}'"
        ))
        .unwrap();
        let (_, refused, _) = publish(&client, &relist, &token, Uuid::now_v7(), &reason).await;
        assert_eq!(refused["code"], 3300, "{refused}");
        assert_eq!(refused["details"]["listing"], forced);
        let (_, refused, _) = publish(&client, &rollback, &token, Uuid::now_v7(), &json!({})).await;
        assert_eq!(refused["code"], 3300, "{refused}");
        assert_eq!(gate_names(&refused), ["listing_allowed"]);
        let frozen = load_release_snapshot(&mut restricted, tenant, app)
            .unwrap()
            .unwrap();
        assert_eq!(frozen.stable.unwrap().version_code, new_code);
    }
    db.batch_execute(&format!(
        "UPDATE mp_miniapp.miniapp SET listing='listed' WHERE id='{app}'"
    ))
    .unwrap();
    let (status, historical, _) =
        publish(&client, &rollback, &token, Uuid::now_v7(), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "{historical}");
    assert_eq!(historical["data"]["release"]["version_ref"], first);
    let historical_code = historical["data"]["release"]["version_code"]
        .as_i64()
        .unwrap();
    assert!(historical_code > new_code);
    let (status, explicit, _) = publish(
        &client,
        &rollback,
        &token,
        Uuid::now_v7(),
        &json!({"to_version_ref":first}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{explicit}");
    let final_code = explicit["data"]["release"]["version_code"]
        .as_i64()
        .unwrap();
    assert!(final_code > historical_code);
    let response = client
        .get(&releases)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let history: Value = response.json().await.unwrap();
    assert_eq!(history["data"]["releases"][0]["version_code"], final_code);
    assert_eq!(history["data"]["events"][0]["kind"], "rollback");
    assert_effects(&mut db, tenant, app);
    server.kill().await.unwrap();
    captcha.stop(true).await;
}
