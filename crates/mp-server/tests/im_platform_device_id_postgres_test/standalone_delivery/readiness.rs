//! Readiness of a running independent IM process against PostgreSQL permissions.

use super::{prepare_tls, Login, Node, NodeOptions, APP_ID, APP_REF};
use diesel::{connection::SimpleConnection, Connection, PgConnection};
use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use uuid::Uuid;

/// Confirms liveness stays up while the serving database permissions are repaired.
#[actix_web::test]
#[ignore = "requires disposable PostgreSQL/Redis and MP_TEST_STANDALONE_GATEWAY_BIN"]
async fn should_report_not_ready_when_gateway_database_permissions_are_lost() {
    let binary = std::env::var_os("MP_TEST_STANDALONE_GATEWAY_BIN").expect("build the IM gateway");
    let redis = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis");
    let database = crate::pg_test_db::fresh_database_url_with_runner("im_gateway_db_readiness");
    let mut db = PgConnection::establish(&database).unwrap();
    let login = Login::create_im(&database, &mut db);
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    db.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','IM probe','standalone-readiness.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
           VALUES ('{host}','{tenant}','hosts_standalone_ready','Standalone Readiness',ARRAY['web']);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
           VALUES ('{tenant}', {APP_ID}, '{host}', 'production');"
    )).unwrap();
    let (directory, https, _) = prepare_tls(&[0x29; 32]).await;
    let runtime_database = format!(
        "{}&options=-c%20role%3Dab_im_app%20-c%20search_path%3Dab_im%2Cpublic",
        login.url
    );
    let hosts = json!([{ "app_ref": APP_REF, "app_id": APP_ID, "tenant_id": tenant }]);
    let mut node = Node::start(
        &binary,
        directory.path(),
        &runtime_database,
        &redis,
        &format!("mp:test-standalone-ready-{}:", Uuid::now_v7()),
        &hosts.to_string(),
        0x81,
        &SigningKey::from_bytes(&[0x72; 32]),
        NodeOptions::default(),
    );
    node.wait_ready(&https).await;

    for (revoke, grant, permission) in [
        (
            format!("REVOKE ab_im_worker FROM {}", login.name),
            format!(
                "GRANT ab_im_worker TO {} WITH INHERIT FALSE, SET TRUE",
                login.name
            ),
            "worker role",
        ),
        (
            "REVOKE UPDATE ON ab_im.pts_counters FROM ab_im_app".into(),
            "GRANT UPDATE ON ab_im.pts_counters TO ab_im_app".into(),
            "PTS counter update",
        ),
    ] {
        db.batch_execute(&revoke).unwrap();
        let ready = https
            .get(format!("https://{}/api/v1/health/ready", node.address))
            .send()
            .await
            .unwrap();
        assert_eq!(
            ready.status(),
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            "lost {permission}"
        );
        let body: Value = ready.json().await.unwrap();
        assert_eq!(body["status"], "not_ready");
        assert_eq!(body["checks"]["im"]["status"], "down");
        assert_eq!(body["checks"]["redis"]["status"], "ok");
        let live = https
            .get(format!("https://{}/api/v1/health/live", node.address))
            .send()
            .await
            .unwrap();
        assert_eq!(live.status(), reqwest::StatusCode::OK);
        db.batch_execute(&grant).unwrap();
        node.wait_ready(&https).await;
    }

    node.stop().await;
    println!("STANDALONE_DATABASE_READINESS_PASS permission_loss=2 recovered=2");
}
