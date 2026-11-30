//! Runs the SDK load probe against a single production IM executable.

use super::*;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

/// Captures the latest registered count, its peak, and successful WebSocket enqueue timings.
#[derive(Default)]
struct Observations {
    workers: Option<usize>,
    registered: Option<usize>,
    peak_registered: usize,
    enqueue_us: Vec<f64>,
}

impl Observations {
    /// Reads the opt-in gateway timings and counts from the disposable fixture log.
    fn read(path: &Path) -> Self {
        let mut observations = Self::default();
        let contents = std::fs::read_to_string(path).unwrap();
        observations.workers = contents.lines().find_map(|line| {
            let (_, started) = line.split_once("actix_server::builder: starting ")?;
            started.strip_suffix(" workers")?.parse().ok()
        });
        for field in contents.split_whitespace() {
            if let Some(count) = field.strip_prefix("registered_devices=") {
                let count = count.parse().unwrap();
                observations.registered = Some(count);
                observations.peak_registered = observations.peak_registered.max(count);
            }
            if let Some(elapsed) = field.strip_prefix("push_enqueue_us=") {
                observations.enqueue_us.push(elapsed.parse().unwrap());
            }
        }
        observations
    }

    /// Returns the nearest-rank latency percentile in the baseline's millisecond unit.
    fn enqueue_p95_ms(&mut self) -> f64 {
        self.enqueue_us.sort_by(f64::total_cmp);
        self.enqueue_us[(95 * self.enqueue_us.len()).div_ceil(100) - 1] / 1000.0
    }
}

/// Passes a real standalone credential fixture to the same client as the compatibility gate.
async fn run_probe(directory: &Path, input: Value) -> Value {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/gates/im-load.sh");
    let mut process = Command::new(script)
        .env("SSL_CERT_FILE", directory.join("cert.pem"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("launch the SDK load probe");
    let output = tokio::time::timeout(Duration::from_secs(1800), async {
        let mut stdin = process.stdin.take().unwrap();
        stdin
            .write_all(&serde_json::to_vec(&input).unwrap())
            .await
            .unwrap();
        drop(stdin);
        process.wait_with_output().await.unwrap()
    })
    .await
    .expect("standalone load probe finished before its deadline");
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let diagnostic = stderr
            .lines()
            .find(|line| line.starts_with("[g3-im]"))
            .or_else(|| stderr.lines().last())
            .unwrap_or("no diagnostic output");
        panic!("SDK load probe failed: {diagnostic}");
    }
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Encodes one disposable account using the SDK operator's existing input format.
fn probe_device(account: Account) -> Value {
    json!({
        "deviceSession": account.device_session.expose(),
        "ed25519SeedHex": hex::encode(account.signer.to_bytes()),
        "noisePrivateKeyHex": hex::encode(account.private),
    })
}

/// Measures one independent gateway and verifies server observations during SDK traffic.
#[actix_web::test]
#[ignore = "requires disposable PostgreSQL/Redis and MP_TEST_STANDALONE_GATEWAY_BIN"]
async fn should_measure_standalone_gateway_with_authenticated_wire2_connections() {
    let connections = std::env::var("MP_TEST_IM_LOAD_CONNECTIONS")
        .map(|value| value.parse::<usize>().expect("numeric connection count"))
        .unwrap_or(2);
    assert!((2..=10_000).contains(&connections));
    let hold_seconds = if connections > 2 { 30 } else { 2 };
    let sample_count = if connections > 2 { 50 } else { 3 };
    let binary = std::env::var_os("MP_TEST_STANDALONE_GATEWAY_BIN").expect("build the IM gateway");
    let redis = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis");
    let database =
        super::super::super::pg_test_db::fresh_database_url_with_runner("im_process_load");
    let mut db = PgConnection::establish(&database).unwrap();
    let auth_login = Login::create(&database, &mut db);
    let im_login = Login::create_im(&database, &mut db);
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    db.batch_execute(&format!(
        "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','IM load','standalone-load.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
         VALUES ('{host}','{tenant}','hosts_standalone_load','Standalone Load',ARRAY['web']);
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', {APP_ID}, '{host}', 'production');
         INSERT INTO mp_saas.tenant_settings (tenant_id, auth_policy)
         VALUES ('{tenant}', '{{\"disabled_scopes\":[\"p2p\"]}}');"
    ))
    .unwrap();
    let scope = DeviceScope {
        tenant_id: tenant,
        host_app_id: host,
    };
    let mut devices = vec![
        probe_device(Account::seed(&mut db, scope, "im-load-sender", 0x42)),
        probe_device(Account::seed(&mut db, scope, "im-load-recipient", 0x43)),
    ];
    devices.extend(super::super::super::seed_im_load_devices(
        &mut db,
        &mut PgConnection::establish(&database).unwrap(),
        scope,
        connections,
    ));

    let secret = [0x29; 32];
    let (directory, https, _) = prepare_tls(&secret).await;
    let telemetry = directory.path().join("gateway-load.log");
    let root = SigningKey::from_bytes(&[0x72; 32]);
    let hosts = json!([{ "app_ref": APP_REF, "app_id": APP_ID, "tenant_id": tenant }]).to_string();
    let gateway_db = format!(
        "{}&options=-c%20role%3Dab_im_app%20-c%20search_path%3Dab_im%2Cpublic",
        im_login.url
    );
    let mut node = Node::start(
        &binary,
        directory.path(),
        &gateway_db,
        &redis,
        &format!("mp:test-standalone-load-{}:", Uuid::now_v7()),
        &hosts,
        0x81,
        &root,
        NodeOptions {
            telemetry: Some(&telemetry),
            ..Default::default()
        },
    );
    node.wait_ready(&https).await;
    let key = discover(&https, &node, &root.verifying_key()).await;
    let endpoint = format!("wss://{}/ws/integrated", node.address);
    let auth_http_limit = 120.max(connections + 32);
    let mut auth = Auth::start(
        directory.path(),
        &auth_login.url,
        &secret,
        &endpoint,
        &key,
        None,
        Some(auth_http_limit),
    )
    .await;
    auth.wait_live(&https).await;
    let mut receipt = run_probe(
        directory.path(),
        json!({
            "authOrigin": auth.origin,
            "wireAppRef": APP_REF,
            "devices": devices,
            "holdSeconds": hold_seconds,
            "sampleCount": sample_count,
            "rampParallelism": connections.min(16),
        }),
    )
    .await;

    assert_eq!(receipt["gate"], "im-load");
    assert_eq!(receipt["appId"], APP_ID);
    assert_eq!(receipt["authenticatedConnections"], connections);
    assert_eq!(receipt["sampleCount"], sample_count);
    assert!(receipt["holdSeconds"].as_f64().unwrap() >= hold_seconds as f64);
    assert!(receipt["deliveryP95Ms"].as_f64().unwrap() > 0.0);
    let initial = Observations::read(&telemetry);
    assert!(
        initial.enqueue_us.len() >= sample_count,
        "independent gateway must report successful WebSocket enqueue timings"
    );
    let mut observed = tokio::time::timeout(Duration::from_secs(20), async {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tick.tick().await;
            let observations = Observations::read(&telemetry);
            if observations.registered == Some(0) {
                return observations;
            }
        }
    })
    .await
    .expect("all registered gateway devices drain after the SDK closes its connections");
    assert_eq!(observed.peak_registered, connections);
    receipt["authFixtureHttpRateLimit"] = json!(auth_http_limit);
    receipt["gatewayWorkers"] = json!(observed.workers.expect("Actix reported worker count"));
    receipt["peakRegisteredDevices"] = json!(observed.peak_registered);
    receipt["registeredDevicesAfterDisconnect"] = json!(observed.registered);
    receipt["pushEnqueueSamples"] = json!(observed.enqueue_us.len());
    let enqueue_p95_ms = observed.enqueue_p95_ms();
    assert!(enqueue_p95_ms > 0.0);
    receipt["pushEnqueueP95Ms"] = json!(enqueue_p95_ms);
    node.stop().await;
    auth.process.kill().await.unwrap();
    println!("STANDALONE_IM_LOAD_RECEIPT {receipt}");
}
