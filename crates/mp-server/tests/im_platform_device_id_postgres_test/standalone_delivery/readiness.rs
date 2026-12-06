//! Readiness of a running independent IM process during maintenance and shutdown.

use super::{prepare_tls, Login, Node, NodeOptions, APP_ID, APP_REF};
use actix_web::http::StatusCode;
use awc::ws::{Frame, Message};
use diesel::{connection::SimpleConnection, Connection, PgConnection};
use ed25519_dalek::SigningKey;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use uuid::Uuid;

/// Starts a gateway with a migrated database, restricted login, and a trusted TLS listener.
async fn start_gateway() -> (
    tempfile::TempDir,
    reqwest::Client,
    awc::Client,
    Node,
    PgConnection,
    Login,
) {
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
    let (directory, https, wss) = prepare_tls(&[0x29; 32]).await;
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
    (directory, https, wss, node, db, login)
}

/// Prometheus can scrape every supported provider before the first push attempt.
#[actix_web::test]
#[ignore = "requires disposable PostgreSQL/Redis and MP_TEST_STANDALONE_GATEWAY_BIN"]
async fn should_export_push_credential_metrics_from_the_standalone_process() {
    // given
    let (_directory, https, _, node, _db, _login) = start_gateway().await;

    // when
    let response = https
        .get(format!("https://{}/metrics", node.address))
        .send()
        .await
        .unwrap();

    // then
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let content_type = response.headers()[reqwest::header::CONTENT_TYPE]
        .to_str()
        .unwrap();
    assert!(content_type.starts_with("text/plain; version=0.0.4"));
    let body = response.text().await.unwrap();
    assert!(body.contains("# TYPE mp_im_push_credential_invalid_total counter"));
    for provider in ["apns", "fcm", "harmony"] {
        let sample = format!("mp_im_push_credential_invalid_total{{provider=\"{provider}\"}} 0");
        assert!(body.lines().any(|line| line == sample));
    }
    node.stop().await;
    println!("STANDALONE_PUSH_METRICS_PASS providers=3");
}

/// Confirms liveness stays up while the serving database permissions are repaired.
#[actix_web::test]
#[ignore = "requires disposable PostgreSQL/Redis and MP_TEST_STANDALONE_GATEWAY_BIN"]
async fn should_report_not_ready_when_gateway_database_permissions_are_lost() {
    let (_directory, https, _, mut node, mut db, login) = start_gateway().await;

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

/// Gives the load balancer a readiness failure and existing sockets time to finish.
#[actix_web::test]
#[ignore = "requires disposable PostgreSQL/Redis and MP_TEST_STANDALONE_GATEWAY_BIN"]
async fn should_refuse_new_websockets_while_draining() {
    let (_directory, https, wss, mut node, _db, _login) = start_gateway().await;
    let endpoint = format!("wss://{}/ws/integrated", node.address);
    let (_, mut socket) = wss.ws(&endpoint).connect().await.unwrap();
    let pid = node.process.id().unwrap().to_string();
    assert!(tokio::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .await
        .unwrap()
        .success());
    let ready_url = format!("https://{}/api/v1/health/ready", node.address);
    let readiness = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(response) = https.get(&ready_url).send().await {
                if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE {
                    break response.json::<Value>().await.unwrap();
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("terminating gateway must publish a readiness 503 before closing the listener");
    assert_eq!(readiness["checks"]["im"]["status"], "down");

    let new_socket = wss.ws(&endpoint).connect().await;
    assert!(matches!(
        new_socket,
        Err(awc::error::WsClientError::InvalidResponseStatus(
            StatusCode::SERVICE_UNAVAILABLE
        ))
    ));
    let probe = b"draining".as_slice();
    socket.send(Message::Ping(probe.into())).await.unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Frame::Pong(payload) = socket.next().await.unwrap().unwrap() {
                break payload;
            }
        }
    })
    .await
    .expect("existing gateway socket should respond during drain");
    assert_eq!(reply.as_ref(), probe);
    socket.send(Message::Close(None)).await.unwrap();
    drop(socket);
    assert!(
        tokio::time::timeout(Duration::from_secs(12), node.process.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    println!("STANDALONE_SHUTDOWN_READINESS_PASS readiness=503 upgrade=503 existing_pong=1");
}
