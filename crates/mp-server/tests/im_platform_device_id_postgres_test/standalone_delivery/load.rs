//! Runs the SDK load probe against a single production IM executable.

use super::*;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

/// Captures device counts and timing samples from both gateway queues.
#[derive(Default)]
struct Observations {
    workers: Option<usize>,
    registered: Option<usize>,
    peak_registered: usize,
    enqueue_us: Vec<f64>,
    offline_dispatch_enqueue_us: Vec<f64>,
    offline_dispatch_commit_us: Vec<f64>,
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
            if let Some(elapsed) = field.strip_prefix("offline_dispatch_enqueue_us=") {
                observations
                    .offline_dispatch_enqueue_us
                    .push(elapsed.parse().unwrap());
            }
            if let Some(elapsed) = field.strip_prefix("offline_dispatch_commit_us=") {
                observations
                    .offline_dispatch_commit_us
                    .push(elapsed.parse().unwrap());
            }
        }
        observations
    }
}

/// Returns the nearest-rank queue latency percentile in milliseconds.
fn enqueue_p95_ms(samples: &mut [f64]) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[(95 * samples.len()).div_ceil(100) - 1] / 1000.0
}

/// Passes the disposable device fixture to an existing SDK operator command.
pub(super) async fn execute_probe(
    directory: &Path,
    script: &str,
    input: Value,
) -> std::process::Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/gates")
        .join(script);
    let mut process = Command::new(script)
        .env("SSL_CERT_FILE", directory.join("cert.pem"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("launch the SDK probe");
    tokio::time::timeout(Duration::from_secs(1800), async {
        let mut stdin = process.stdin.take().unwrap();
        stdin
            .write_all(&serde_json::to_vec(&input).unwrap())
            .await
            .unwrap();
        drop(stdin);
        process.wait_with_output().await.unwrap()
    })
    .await
    .expect("standalone SDK probe finished before its deadline")
}

/// Extracts the bounded CLI failure from the probe's diagnostic output.
pub(super) fn probe_diagnostic(stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    stderr
        .lines()
        .find(|line| line.starts_with("[g3-im]"))
        .or_else(|| stderr.lines().last())
        .unwrap_or("no diagnostic output")
        .to_owned()
}

/// Encodes one disposable account using the SDK operator's existing input format.
fn probe_device(account: Account) -> Value {
    json!({
        "deviceSession": account.device_session.expose(),
        "ed25519SeedHex": hex::encode(account.signer.to_bytes()),
        "noisePrivateKeyHex": hex::encode(account.private),
    })
}

/// Provides real Auth credentials, a WSS gateway and disposable bound devices.
pub(super) struct ProbeFixture {
    pub(super) directory: tempfile::TempDir,
    pub(super) endpoint: String,
    pub(super) auth: Auth,
    pub(super) devices: Vec<Value>,
    node: Node,
    auth_http_limit: usize,
    // Dropping a fixture login removes its role grants, so keep both until the processes stop.
    _logins: [Login; 2],
}

impl ProbeFixture {
    /// Starts an isolated Auth and IM pair with the requested number of bound devices.
    pub(super) async fn start(connections: usize, telemetry: bool) -> Self {
        let binary =
            std::env::var_os("MP_TEST_STANDALONE_GATEWAY_BIN").expect("build the IM gateway");
        let redis = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis");
        let database =
            super::super::super::pg_test_db::fresh_database_url_with_runner("im_process_probe");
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
        let telemetry_path = directory.path().join("gateway-load.log");
        let root = SigningKey::from_bytes(&[0x72; 32]);
        let hosts =
            json!([{ "app_ref": APP_REF, "app_id": APP_ID, "tenant_id": tenant }]).to_string();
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
                telemetry: telemetry.then_some(telemetry_path.as_path()),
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
            telemetry.then_some(auth_http_limit),
        )
        .await;
        auth.wait_live(&https).await;
        Self {
            directory,
            endpoint,
            auth,
            devices,
            node,
            auth_http_limit,
            _logins: [auth_login, im_login],
        }
    }

    /// Stops both roles after the SDK probe releases its connections.
    pub(super) async fn stop(mut self) {
        self.node.stop().await;
        self.auth.process.kill().await.unwrap();
    }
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
    let fixture = ProbeFixture::start(connections, true).await;
    let telemetry = fixture.directory.path().join("gateway-load.log");
    let output = execute_probe(
        fixture.directory.path(),
        "im-load.sh",
        json!({
            "authOrigin": fixture.auth.origin,
            "wireAppRef": APP_REF,
            "devices": fixture.devices,
            "holdSeconds": hold_seconds,
            "sampleCount": sample_count,
            "rampParallelism": connections.min(16),
        }),
    )
    .await;
    assert!(
        output.status.success(),
        "SDK load probe failed: {}",
        probe_diagnostic(&output.stderr)
    );
    let mut receipt: Value = serde_json::from_slice(&output.stdout).unwrap();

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
    assert_eq!(
        initial.offline_dispatch_enqueue_us.len(),
        sample_count,
        "independent gateway must report one successful offline dispatch enqueue per committed incoming message"
    );
    assert_eq!(
        initial.offline_dispatch_commit_us.len(),
        sample_count,
        "independent gateway must report the completed transaction for every sampled push intent"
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
    receipt["authFixtureHttpRateLimit"] = json!(fixture.auth_http_limit);
    receipt["gatewayWorkers"] = json!(observed.workers.expect("Actix reported worker count"));
    receipt["peakRegisteredDevices"] = json!(observed.peak_registered);
    receipt["registeredDevicesAfterDisconnect"] = json!(observed.registered);
    receipt["pushEnqueueSamples"] = json!(observed.enqueue_us.len());
    let websocket_p95 = enqueue_p95_ms(&mut observed.enqueue_us);
    assert!(websocket_p95 > 0.0);
    receipt["pushEnqueueP95Ms"] = json!(websocket_p95);
    receipt["offlineDispatchEnqueueSamples"] = json!(observed.offline_dispatch_enqueue_us.len());
    receipt["offlineDispatchEnqueueScope"] = json!("postgres_intent_insert");
    let offline_p95 = enqueue_p95_ms(&mut observed.offline_dispatch_enqueue_us);
    assert!(offline_p95.is_finite() && offline_p95 > 0.0);
    receipt["offlineDispatchEnqueueP95Ms"] = json!(offline_p95);
    receipt["offlineDispatchCommitSamples"] = json!(observed.offline_dispatch_commit_us.len());
    receipt["offlineDispatchCommitScope"] = json!("postgres_message_transaction");
    let commit_p95 = enqueue_p95_ms(&mut observed.offline_dispatch_commit_us);
    assert!(commit_p95.is_finite() && commit_p95 >= offline_p95);
    receipt["offlineDispatchCommitP95Ms"] = json!(commit_p95);
    fixture.stop().await;
    println!("STANDALONE_IM_LOAD_RECEIPT {receipt}");
}
