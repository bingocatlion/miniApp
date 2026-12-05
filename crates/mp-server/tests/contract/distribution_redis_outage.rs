//! F4 14.3 verifies the public distribution APIs on one running server across Redis loss.

#[path = "../support/fixture_proxy.rs"]
mod fixture_proxy;

use super::*;
use fixture_proxy::FixtureProxy;
use mp_server::repository::diesel_impl::manifest_token::ManifestTokenRepository;

const SKIPPED_REPLAY_CHECKS: &str = "mp_host_sig_replay_check_skipped_total";

/// Reads the actual HTTP readiness endpoint before requests for each outage phase.
async fn wait_for_redis(client: &reqwest::Client, origin: &str, expected: &str) -> Value {
    let url = format!("{origin}/api/v1/health/ready");
    let mut response = Value::Null;
    let result = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let reply = client.get(&url).send().await.unwrap();
            assert_eq!(reply.status(), reqwest::StatusCode::OK);
            response = reply.json().await.unwrap();
            if response["checks"]["redis"]["status"] == expected {
                let status = if expected == "ok" {
                    "ready"
                } else {
                    "degraded"
                };
                assert_eq!(response["status"], status);
                assert_eq!(response["checks"]["db"]["status"], "ok");
                return;
            }
            tokio::time::sleep(Duration::from_millis(75)).await;
        }
    })
    .await;
    assert!(
        result.is_ok(),
        "expected Redis status {expected}: {response}"
    );
    json!({"httpStatus": 200, "body": response})
}

/// Reads a single bounded distribution counter from the actual process, not the fixture.
async fn skipped_replay_checks(client: &reqwest::Client, origin: &str) -> u64 {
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
    metrics
        .lines()
        .find_map(|line| line.strip_prefix(SKIPPED_REPLAY_CHECKS)?.strip_prefix(' '))
        .expect("distribution replay-skip metric")
        .parse()
        .unwrap()
}

/// Confirms the manifest and signed launch request can each cold-read a PostgreSQL release.
#[tokio::test]
async fn should_serve_cold_manifest_and_launch_when_redis_disconnects() {
    let database_url = adapter_startup::serving_database("dist_redis_outage");
    let admin = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
    let mut database = reqwest::Url::parse(&database_url).unwrap();
    database.set_username(admin.username()).unwrap();
    database.set_password(admin.password()).unwrap();
    let mut owner = PgConnection::establish(database.as_str()).unwrap();
    let role = format!("dist_redis_outage_{}", Uuid::new_v4().simple());
    let (tenant, host, device) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_dist_app, mp_identity_app TO {role};
         GRANT SELECT ON public.__diesel_schema_migrations TO {role};
         INSERT INTO public.tenants(id, name, domain) VALUES ('{tenant}', 'Redis outage', 'outage.fixture.invalid');
         INSERT INTO mp_identity.host_app(id, tenant_id, host_ref, name, platforms)
           VALUES ('{host}', '{tenant}', 'redis-outage-fixture', 'Redis outage', ARRAY['ios']);
         INSERT INTO mp_auth.device_key(id, tenant_id, host_app_id, device_hash, public_key, platform)
           VALUES ('{device}', '{tenant}', '{host}', decode(repeat('ab',32),'hex'), decode(repeat('cd',32),'hex'), 'ios');"
    )).unwrap();
    database.set_username(&role).unwrap();
    database.set_password(None).unwrap();
    let device = manifest_fixture::Device {
        tenant,
        host,
        id: device,
    };
    let token =
        ManifestTokenRepository::issue(&mut owner, tenant, host, device.id, Utc::now()).unwrap();

    let mut redis = reqwest::Url::parse(&std::env::var("MP_TEST_REDIS_URL").unwrap()).unwrap();
    assert_eq!(redis.host_str(), Some("127.0.0.1"));
    let upstream = redis.socket_addrs(|| Some(6379)).unwrap()[0];
    let mut proxy = Some(FixtureProxy::start(upstream).await);
    let address = proxy.as_ref().unwrap().address;
    redis.set_port(Some(address.port())).unwrap();
    let prefix = format!("mp:dist-redis-outage:{tenant}:");
    let directory = tempfile::tempdir().unwrap();
    let kms_key = directory.path().join("kms.key");
    std::fs::write(&kms_key, [0x53; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    let (host_key, signing_key) = seed_host_key(&mut owner, &kms, host).await;
    let envelope = kms.wrap("fixture-outage-cdn", &[17; 32]).await.unwrap();
    let cdn_key = directory.path().join("cdn.envelope");
    std::fs::write(&cdn_key, envelope).unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(6))
        .build()
        .unwrap();
    let (mut server, origin) = start_server(
        &client,
        directory.path(),
        database.as_str(),
        &[
            ("CACHE_BACKEND", "redis"),
            ("REDIS_URL", redis.as_str()),
            ("REDIS_KEY_PREFIX", &prefix),
            ("KMS_BACKEND", "local"),
            ("KMS_LOCAL_KEY_FILE", kms_key.to_str().unwrap()),
            ("KMS_HOST_KEY_WRAP_REF", HOST_WRAP_REF),
            ("MANIFEST_CDN_BASE", "https://cdn.fixture.invalid/dist"),
            ("CDN_SIGN_KEY_REF", "fixture-outage-cdn"),
            ("CDN_SIGN_KEY_ENVELOPE_FILE", cdn_key.to_str().unwrap()),
        ],
    )
    .await;

    let mut phases = Vec::new();
    for (phase, ready, manifest_code, launch_code, skipped) in [
        ("healthy", "ok", 7_301, 7_302, 0),
        ("disconnected", "degraded", 7_303, 7_304, 1),
        ("reconnected", "ok", 7_305, 7_306, 1),
    ] {
        match phase {
            "disconnected" => proxy.take().unwrap().stop().await,
            "reconnected" => proxy = Some(FixtureProxy::start_at(address, upstream).await),
            _ => (),
        }
        let status = wait_for_redis(&client, &origin, ready).await;
        // The two distinct applications are created after entering the phase, so neither
        // request can use release data cached by the other request or by an earlier phase.
        for code in [manifest_code, launch_code] {
            manifest_fixture::seed_manifest_release(
                &mut owner,
                &device,
                Uuid::now_v7(),
                "stable",
                code,
                "1.8.0",
            );
        }
        let manifest = client
            .get(format!(
                "{origin}/v1/dist/apps/alias_{manifest_code}/manifest"
            ))
            .query(&[("mt", token.token.expose())])
            .send()
            .await
            .unwrap();
        let manifest_status = manifest.status().as_u16();
        let manifest: Value = manifest.json().await.unwrap();
        assert_eq!(
            (manifest_status, &manifest["code"]),
            (200, &json!(0)),
            "{phase}: {manifest}"
        );
        assert_eq!(manifest["data"]["versionCode"], manifest_code);
        let package =
            reqwest::Url::parse(manifest["data"]["packageUrl"].as_str().unwrap()).unwrap();
        assert_eq!(
            (package.scheme(), package.host_str()),
            ("https", Some("cdn.fixture.invalid"))
        );

        let launch = signed(
            &client,
            &origin,
            "/v1/dist/launch:check",
            &host_key.host_key,
            &signing_key,
            &json!({"app_id": format!("alias_{launch_code}"),
                   "device_key_ref": PublicIdKind::DeviceKey.encode(device.id.as_u128()),
                   "installed_version_code": launch_code, "request_id": Uuid::now_v7()}),
        )
        .header("X-Dimina-Version", "2.0.0")
        .send()
        .await
        .unwrap();
        let launch_status = launch.status().as_u16();
        let launch: Value = launch.json().await.unwrap();
        assert_eq!(
            (launch_status, &launch["code"]),
            (200, &json!(0)),
            "{phase}: {launch}"
        );
        let launch_data = &launch["data"];
        assert_eq!(launch_data["allowed"], true);
        assert_eq!(launch_data["version_code"], launch_code);
        assert_eq!(launch_data["path"], "pages/index");
        let ticket_issued = launch_data["launch_ticket"]
            .as_str()
            .is_some_and(|ticket| ticket.starts_with("mplt_"));
        assert!(ticket_issued, "{phase}: launch ticket missing");
        assert_eq!(
            skipped_replay_checks(&client, &origin).await,
            skipped,
            "{phase}"
        );
        phases.push(json!({
            "phase": phase,
            "readiness": status,
            "manifest": {"httpStatus": manifest_status, "code": manifest["code"],
                "versionCode": manifest["data"]["versionCode"], "cdnHost": package.host_str()},
            "launch": {"httpStatus": launch_status, "code": launch["code"], "allowed": launch_data["allowed"],
                "versionCode": launch_data["version_code"], "path": launch_data["path"], "ticketIssued": ticket_issued},
            "metrics": { (SKIPPED_REPLAY_CHECKS): skipped }
        }));
    }
    if let Some(path) = std::env::var_os("MP_TEST_DIST_REDIS_RECEIPT") {
        std::fs::write(path, serde_json::to_string_pretty(&phases).unwrap() + "\n").unwrap();
    }
    server.kill().await.unwrap();
    proxy.unwrap().stop().await;
}
