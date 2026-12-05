//! Exercises SDK clients against the real local Auth and distribution process.

use super::{adapter_startup, pg_test_db, seed_device, seed_manifest_release, Device};
use actix_web::{web, App, HttpRequest, HttpResponse, HttpServer};
use diesel::sql_types::Bool;
use diesel::{
    connection::SimpleConnection,
    sql_types::{Binary, Nullable, Text, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use ed25519_dalek::{Signer, SigningKey};
use mp_kernel::{
    host_key::{derive_sign_key, GeneratedHostKey},
    ids::PublicIdKind,
};
use mp_sdk_core::{
    app_session::BindOptions,
    device_session::DeviceSigner,
    native_account::{NativeLoginIdKind, NativeLoginProof, NativeOtpPurpose},
    readiness::AccountState,
    HostIdentity, MpConfig, MpSdkBuilder, SdkResult,
};
use mp_server::security::kms::{KmsEnvelope, LocalKmsEnvelope};
use serde_json::Value;
use std::{net::TcpListener, sync::Arc, time::Duration as Wait};
use tokio::sync::mpsc;
use uuid::Uuid;
use zeroize::Zeroizing;

#[path = "native_account_store.rs"]
mod store;

#[path = "native_account_files.rs"]
mod files;

#[path = "native_account_request.rs"]
mod request;

#[path = "native_account_track.rs"]
mod track;

#[path = "native_account_virtual_files.rs"]
mod virtual_files;

#[path = "native_account_video.rs"]
mod video;

#[cfg(feature = "im")]
#[path = "native_account_wire2.rs"]
mod wire2;

const CONTACT: &str = "native-sdk@example.org";
const PASSWORD: &str = "local-native-sdk-password";
const DELIVERY_KEY: &str = "local-native-sdk-notify";
const HOST_KEY_REF: &str = "local:native-sdk-host";
const TENANT_KEY_REF: &str = "local:native-sdk-tenant";
const CDN_KEY_REF: &str = "local:native-sdk-cdn";

/// Runs one SDK contract with temporary loopback trust confined to its subprocess.
async fn run_with_test_tls(test: &str, tls_env: &str) {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("tls.conf");
    std::fs::write(&config,
        "[req]\nprompt = no\ndistinguished_name = dn\nx509_extensions = ext\n[dn]\nCN = localhost\n[ext]\nsubjectAltName = DNS:localhost,IP:127.0.0.1\nbasicConstraints = critical,CA:FALSE\n"
    ).unwrap();
    let cert = directory.path().join("cert.pem");
    let generated = tokio::process::Command::new("openssl")
        .args([
            "req", "-new", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-config",
        ])
        .arg(config)
        .arg("-out")
        .arg(&cert)
        .arg("-keyout")
        .arg(directory.path().join("tls.key"))
        .output()
        .await
        .unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let status = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--include-ignored"])
        .env(tls_env, directory.path())
        .env("SSL_CERT_FILE", cert)
        .env("NO_PROXY", "localhost,127.0.0.1")
        .kill_on_drop(true)
        .status()
        .await
        .unwrap();
    assert!(status.success(), "loopback SDK test exited with {status}");
}

struct FixtureSigner(SigningKey);

#[async_trait::async_trait]
impl DeviceSigner for FixtureSigner {
    /// Supplies the real Ed25519 public key used when enrolling the SDK device.
    fn public_key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// Signs the issuer-bound challenge on behalf of the trusted fixture host.
    async fn sign(&self, message: &[u8]) -> SdkResult<[u8; 64]> {
        Ok(self.0.sign(message).to_bytes())
    }
}

#[derive(QueryableByName)]
struct Durable {
    #[diesel(sql_type = Bool)]
    ok: bool,
}

struct Delivery {
    destination: String,
    code: Zeroizing<String>,
}

struct NativeAccountStack {
    admin: PgConnection,
    tenant: Uuid,
    device: Device,
    app_ref: String,
    credential: GeneratedHostKey,
    origin: String,
    auth_origin: String,
    directory: tempfile::TempDir,
    process: tokio::process::Child,
    auth_handle: actix_web::dev::ServerHandle,
    gateway_handle: actix_web::dev::ServerHandle,
    delivered: mpsc::UnboundedReceiver<Delivery>,
    #[cfg(feature = "im")]
    wire2: Option<wire2::Gateway>,
}

impl NativeAccountStack {
    /// Starts the serving process, canonical issuer proxy, and the loopback delivery sink.
    async fn start() -> Self {
        Self::start_with(None).await
    }

    /// Optionally connects the issuer to a separately deployed IM gateway.
    async fn start_with(tls: Option<&std::path::Path>) -> Self {
        let mut database =
            reqwest::Url::parse(&adapter_startup::serving_database("native_sdk_live")).unwrap();
        let admin_url = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
        database.set_username(admin_url.username()).unwrap();
        database.set_password(admin_url.password()).unwrap();
        let mut admin = PgConnection::establish(database.as_str()).unwrap();
        let device = seed_device(&mut admin, "native-sdk-live");
        let Device { tenant, host, .. } = device;
        let app = Uuid::now_v7();
        let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
        seed_manifest_release(&mut admin, &device, app, "stable", 4800, "1.0.0");
        let role = format!("native_sdk_{}", Uuid::new_v4().simple());
        admin.batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_auth_app, mp_dist_app, mp_file_app, mp_identity_app, mp_platform_app TO {role};
             GRANT mp_auth_worker, mp_dist_worker, mp_notify_worker, mp_analytics_worker,
                   mp_audit_worker, mp_platform_worker, mp_identity_worker TO {role} WITH INHERIT FALSE, SET TRUE;
             GRANT SELECT ON public.__diesel_schema_migrations TO {role};
             UPDATE mp_identity.host_app SET platforms=ARRAY['ios','android','web','harmony'], user_source='native' WHERE id='{host}';
             UPDATE mp_miniapp.miniapp SET app_id='{app_ref}' WHERE id='{app}';
             INSERT INTO mp_saas.tenant_domain (tenant_id,kind,domain,state,verify_token)
                  VALUES ('{tenant}','auth_issuer','127.0.0.1','active','fixture');"
        )).unwrap();
        database.set_username(&role).unwrap();
        database.set_password(None).unwrap();

        let directory = tempfile::tempdir().unwrap();
        let kms_file = directory.path().join("kms.key");
        std::fs::write(&kms_file, [0x35; 32]).unwrap();
        let kms = LocalKmsEnvelope::from_file("development", &kms_file).unwrap();
        let cdn_envelope = directory.path().join("cdn.envelope");
        std::fs::write(
            &cdn_envelope,
            kms.wrap(CDN_KEY_REF, &[0x57; 32]).await.unwrap(),
        )
        .unwrap();
        let credential = GeneratedHostKey::generate().unwrap();
        let signing_key = derive_sign_key(&credential.host_key, &credential.secret);
        let wrapped = kms
            .wrap(HOST_KEY_REF, signing_key.as_slice())
            .await
            .unwrap();
        diesel::sql_query("INSERT INTO mp_identity.host_app_key (host_app_id,host_key,secret_hash,sign_key_enc) VALUES ($1,$2,'fixture',$3)")
            .bind::<SqlUuid, _>(host)
            .bind::<Text, _>(&credential.host_key)
            .bind::<Binary, _>(&wrapped)
            .execute(&mut admin).unwrap();

        let (codes, delivered) = mpsc::unbounded_channel::<Delivery>();
        let sink = TcpListener::bind("127.0.0.1:0").unwrap();
        let notification_url = format!("http://{}/email", sink.local_addr().unwrap());
        let gateway = HttpServer::new(move || {
            App::new().app_data(web::Data::new(codes.clone())).route(
                "/email",
                web::post().to(
                    |request: HttpRequest,
                     body: web::Json<Value>,
                     codes: web::Data<mpsc::UnboundedSender<Delivery>>| async move {
                        assert_eq!(
                            request
                                .headers()
                                .get("Authorization")
                                .unwrap()
                                .to_str()
                                .unwrap(),
                            format!("Bearer {DELIVERY_KEY}")
                        );
                        let destination = body["destination"].as_str().unwrap().to_owned();
                        let code = body["code"].as_str().unwrap();
                        assert!(code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()));
                        codes
                            .send(Delivery {
                                destination,
                                code: Zeroizing::new(code.to_owned()),
                            })
                            .unwrap();
                        HttpResponse::Accepted().finish()
                    },
                ),
            )
        })
        .workers(1)
        .listen(sink)
        .unwrap()
        .run();
        let gateway_handle = gateway.handle();
        actix_web::rt::spawn(gateway);

        let redis = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let namespace = format!("mp:native-sdk-live:{}:", Uuid::now_v7());
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let origin = format!("http://127.0.0.1:{port}");
        let transfer_key = Uuid::new_v4().simple().to_string();
        let settings = vec![
            ("MP_ROLE", "api,auth,worker"),
            ("CACHE_BACKEND", "redis"),
            ("REDIS_URL", &redis),
            ("REDIS_KEY_PREFIX", &namespace),
            ("KMS_BACKEND", "local"),
            ("KMS_LOCAL_KEY_FILE", kms_file.to_str().unwrap()),
            ("KMS_HOST_KEY_WRAP_REF", HOST_KEY_REF),
            ("KMS_TENANT_KEY_WRAP_REF", TENANT_KEY_REF),
            ("MANIFEST_CDN_BASE", "https://cdn.fixture.invalid/dist"),
            ("CDN_SIGN_KEY_REF", CDN_KEY_REF),
            ("CDN_SIGN_KEY_ENVELOPE_FILE", cdn_envelope.to_str().unwrap()),
            ("APP__STORAGE_TRANSFER__BASE_URL", origin.as_str()),
            ("APP__STORAGE_TRANSFER__SIGNING_KEY", transfer_key.as_str()),
            ("NATIVE_OTP_EMAIL_URL", &notification_url),
            ("NATIVE_OTP_SMS_URL", &notification_url),
            ("NATIVE_OTP_DELIVERY_BEARER", DELIVERY_KEY),
        ];
        #[cfg(feature = "im")]
        let wire2 = match tls {
            Some(tls) => Some(
                wire2::Gateway::start(
                    &mut admin,
                    &database,
                    directory.path(),
                    tls,
                    (&redis, &namespace),
                    &kms,
                    wire2::Binding {
                        tenant,
                        host,
                        app,
                        reference: &app_ref,
                    },
                )
                .await,
            ),
            None => None,
        };
        #[cfg(feature = "im")]
        let settings = {
            let mut settings = settings;
            if let Some(gateway) = &wire2 {
                settings.extend(gateway.auth_settings());
            }
            settings
        };
        #[cfg(not(feature = "im"))]
        assert!(tls.is_none());
        let mut process =
            adapter_startup::spawn_server(directory.path(), database.as_str(), port, &settings);
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Wait::from_secs(5))
            .build()
            .unwrap();
        tokio::time::timeout(Wait::from_secs(12), async {
            loop {
                assert!(
                    process.try_wait().unwrap().is_none(),
                    "native stack exited: {}",
                    std::fs::read_to_string(directory.path().join("stderr.log")).unwrap()
                );
                if client
                    .get(format!("{origin}/api/v1/health/live"))
                    .send()
                    .await
                    .is_ok_and(|response| response.status().is_success())
                {
                    break;
                }
                tokio::time::sleep(Wait::from_millis(50)).await;
            }
        })
        .await
        .expect("start the live native account stack");

        // Model the HTTPS edge's canonical Host while keeping both test listeners on ephemeral loopback ports.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let auth_origin = format!("http://{}", listener.local_addr().unwrap());
        let backend = origin.clone();
        let auth = HttpServer::new(move || {
            let client = client.clone();
            let backend = backend.clone();
            let relay = move |request: HttpRequest, body: web::Bytes| {
                let method =
                    reqwest::Method::from_bytes(request.method().as_str().as_bytes()).unwrap();
                let path = request.uri().path_and_query().unwrap();
                let mut forward = client
                    .request(method, format!("{backend}{path}"))
                    .header("Host", "127.0.0.1");
                for name in [
                    "authorization",
                    "content-type",
                    "x-host-key",
                    "x-host-ts",
                    "x-host-sign",
                    "x-device-session",
                    "x-wire2-device-key",
                    "x-wire2-device-proof",
                    "x-request-id",
                    "x-sdk-version",
                ] {
                    if let Some(value) = request.headers().get(name) {
                        forward = forward.header(name, value.as_bytes());
                    }
                }
                async move {
                    let reply = forward.body(body).send().await.unwrap();
                    let status =
                        actix_web::http::StatusCode::from_u16(reply.status().as_u16()).unwrap();
                    let mut response = HttpResponse::build(status);
                    if let Some(location) = reply.headers().get(reqwest::header::LOCATION) {
                        response.insert_header(("location", location.to_str().unwrap()));
                    }
                    response
                        .content_type("application/json")
                        .body(reply.bytes().await.unwrap())
                }
            };
            App::new()
                .service(web::scope("/oauth2").default_service(web::post().to(relay.clone())))
                .route("/v1/open/store:push", web::post().to(relay.clone()))
                .route("/v1/open/store", web::get().to(relay.clone()))
                .route("/v1/open/files:presign", web::post().to(relay.clone()))
                .route(
                    "/v1/open/files/{file}:complete",
                    web::post().to(relay.clone()),
                )
                .route(
                    "/v1/open/files/{file}:download",
                    web::get().to(relay.clone()),
                )
                .route("/v1/open/files/{file}", web::get().to(relay))
        })
        .workers(1)
        .listen(listener)
        .unwrap()
        .run();
        let auth_handle = auth.handle();
        actix_web::rt::spawn(auth);

        Self {
            admin,
            tenant,
            device,
            app_ref,
            credential,
            origin,
            auth_origin,
            directory,
            process,
            auth_handle,
            gateway_handle,
            delivered,
            #[cfg(feature = "im")]
            wire2,
        }
    }

    /// Receives an OTP from the leased notification worker's configured mail gateway.
    async fn next_code(&mut self) -> Zeroizing<String> {
        self.next_code_for(CONTACT).await
    }

    /// Matches the notification to the contact whose challenge the SDK requested.
    async fn next_code_for(&mut self, destination: &str) -> Zeroizing<String> {
        let delivery = tokio::time::timeout(Wait::from_secs(8), self.delivered.recv())
            .await
            .expect("worker delivered the native code")
            .unwrap();
        assert_eq!(delivery.destination, destination);
        delivery.code
    }

    /// Moves the isolated registration challenge past its contact cooldown.
    fn age_registration(&mut self, public_key: Option<&[u8]>) {
        let changed = diesel::sql_query(
            "UPDATE mp_auth.native_otp_challenge c
             SET created_at=c.created_at-interval '2 minutes',
                 expires_at=c.expires_at-interval '2 minutes',
                 consumed_at=c.consumed_at-interval '2 minutes'
             FROM mp_auth.device_key d
             WHERE c.tenant_id=$1 AND c.purpose='register' AND c.consumed_at IS NOT NULL
               AND d.tenant_id=c.tenant_id AND d.id=c.device_key_id
               AND ($2 IS NULL OR d.public_key=$2)",
        )
        .bind::<SqlUuid, _>(self.tenant)
        .bind::<Nullable<Binary>, _>(public_key)
        .execute(&mut self.admin)
        .unwrap();
        assert_eq!(changed, 1);
    }

    /// Checks persistent account and session state after the client signs out.
    async fn complete(mut self, user: &str) {
        let durable = diesel::sql_query(
            "SELECT (SELECT count(*) = 1 FROM mp_auth.mp_user WHERE tenant_id=$1 AND source='native' AND user_ref=$2)
                AND (SELECT count(*) = 2 AND bool_and(consumed_at IS NOT NULL) FROM mp_auth.native_otp_challenge WHERE tenant_id=$1)
                AND (SELECT count(*) = 6 AND bool_and(revoked_at IS NOT NULL) FROM mp_auth.device_session WHERE tenant_id=$1)
                AND NOT EXISTS (SELECT 1 FROM mp_auth.device_key WHERE tenant_id=$1 AND user_id IS NOT NULL) AS ok"
        ).bind::<SqlUuid,_>(self.tenant).bind::<Text,_>(user).get_result::<Durable>(&mut self.admin).unwrap();
        assert!(
            durable.ok,
            "account creation, code consumption and session revocation must be durable"
        );
        self.stop().await;
    }

    /// Stops the child processes after all contract assertions have passed.
    async fn stop(mut self) {
        #[cfg(feature = "im")]
        if let Some(gateway) = self.wire2.take() {
            gateway.stop().await;
        }
        self.process.kill().await.unwrap();
        self.auth_handle.stop(false).await;
        self.gateway_handle.stop(false).await;
    }
}

/// Drives the Rust SDK through device proof, delivery, registration, login, and app binding.
#[actix_web::test]
async fn should_register_bind_and_sign_in_through_the_live_native_account_stack() {
    let mut stack = NativeAccountStack::start().await;
    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: stack.credential.host_key.clone(),
        host_secret: stack.credential.secret.clone(),
        base_url: stack.origin.clone(),
        storage_root: stack.directory.path().join("sdk"),
    })
    .auth_issuer(stack.auth_origin.clone())
    .identity(HostIdentity::Native)
    .device(
        "live-native-sdk",
        "ios",
        Arc::new(FixtureSigner(SigningKey::from_bytes(&[0x72; 32]))),
    )
    .build()
    .await
    .unwrap();

    let account = sdk.native_account().unwrap();
    assert_eq!(
        account
            .request_code(CONTACT, NativeOtpPurpose::Register)
            .await
            .unwrap(),
        Wait::from_secs(600)
    );
    let code = stack.next_code().await;
    let user = account
        .register(CONTACT, NativeLoginIdKind::Email, PASSWORD, &code)
        .await
        .unwrap();
    let launch = sdk.prepare_launch(&stack.app_ref).await.unwrap();
    let ticket = launch
        .ticket
        .expect("production distribution issued a launch ticket");
    let bound = sdk
        .bind_app(
            &stack.app_ref,
            BindOptions {
                launch_ticket: &ticket,
                host_user_token: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(bound.user_ref().unwrap(), user);
    sdk.on_host_logout().await.unwrap();
    assert!(bound.user_ref().is_err());
    assert!(sdk.verify_launch_ticket(&ticket, &stack.app_ref).is_err());

    assert_eq!(
        account
            .login(CONTACT, NativeLoginProof::Password(PASSWORD))
            .await
            .unwrap(),
        user
    );
    sdk.on_host_logout().await.unwrap();
    let limited = account
        .request_code(CONTACT, NativeOtpPurpose::Login)
        .await
        .unwrap_err();
    assert_eq!(limited.error_code(), 1005);
    stack.age_registration(None);
    assert_eq!(
        account
            .request_code(CONTACT, NativeOtpPurpose::Login)
            .await
            .unwrap(),
        Wait::from_secs(600)
    );
    let code = stack.next_code().await;
    assert_eq!(
        account
            .login(CONTACT, NativeLoginProof::Otp(&code))
            .await
            .unwrap(),
        user
    );
    sdk.on_host_logout().await.unwrap();
    assert_eq!(sdk.readiness().account, AccountState::Unbound);

    sdk.shutdown().await.unwrap();
    stack.complete(&user).await;
}

/// Runs the generated Web SDK through the same live authority and delivery worker.
#[actix_web::test]
#[ignore = "requires an installed Playwright browser and the built Web host/WASM artifacts"]
async fn should_complete_live_native_account_in_the_web_host() {
    let mut command = tokio::process::Command::new("node");
    command.arg("sdk/platforms/web/browser/native-account-contract.mjs");
    run_live_host(command, "Web").await;
}

/// Drives the installed Android host dialog through the same loopback authority.
#[actix_web::test]
#[ignore = "requires the Android native account APKs and an isolated local ADB device"]
async fn should_complete_live_native_account_in_android_dialog() {
    let mut command = tokio::process::Command::new("node");
    command.arg("sdk/bindings-ffi/tests/native-account/android-fixture.mjs");
    run_live_host(command, "Android dialog").await;
}

/// Drives the SwiftUI native account sheet through the real authority and delivery worker.
#[actix_web::test]
#[ignore = "requires an installed iOS Simulator and the compiled native account UI test target"]
async fn should_complete_live_native_account_in_ios_sheet() {
    let mut command = tokio::process::Command::new("node");
    command.arg("sdk/bindings-ffi/tests/native-account/ios-fixture.mjs");
    run_live_host_with_timeout(command, "iOS sheet", Wait::from_secs(180)).await;
}

/// Drives the generated Swift host against the same authority and delivery worker.
#[actix_web::test]
#[ignore = "requires the compiled Swift native account probe"]
async fn should_complete_live_native_account_through_swift() {
    let executable = absolute_fixture_path("MP_TEST_NATIVE_SWIFT_PROBE");
    run_live_host(tokio::process::Command::new(executable), "Swift").await;
}

/// Drives the generated Kotlin bindings on the JVM with the actual native library.
#[actix_web::test]
#[ignore = "requires the compiled Kotlin native account probe and JVM libraries"]
async fn should_complete_live_native_account_through_kotlin() {
    let executable = absolute_fixture_path("MP_TEST_NATIVE_KOTLIN_JAVA");
    let native_library = absolute_fixture_path("MP_TEST_NATIVE_FFI_LIB_DIR");
    let classpath = std::env::var_os("MP_TEST_NATIVE_KOTLIN_CLASSPATH")
        .expect("compiled probe and JVM dependencies");
    let mut command = tokio::process::Command::new(executable);
    command
        .arg(format!("-Djna.library.path={}", native_library.display()))
        .arg("-cp")
        .arg(classpath)
        .arg("ProbeKt");
    run_live_host(command, "Kotlin/JVM").await;
}

/// Resolves a prebuilt probe or its local runtime without searching or downloading tools.
fn absolute_fixture_path(name: &str) -> std::path::PathBuf {
    let path =
        std::path::PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")));
    assert!(
        path.is_absolute() && path.exists(),
        "{name} must name an installed absolute path"
    );
    path
}

/// Supplies isolated fixture data through pipes and verifies its durable outcome.
async fn run_live_host(command: tokio::process::Command, platform: &str) {
    run_live_host_with_timeout(command, platform, Wait::from_secs(45)).await;
}

/// Allows the simulator driver to complete keyboard and window animations between requests.
async fn run_live_host_with_timeout(
    command: tokio::process::Command,
    platform: &str,
    timeout: Wait,
) {
    let mut stack = NativeAccountStack::start().await;
    let user = drive_host(&mut stack, command, platform, timeout).await;
    stack.complete(&user).await;
}

/// Drives one foreign host and returns the public account it bound and then signed out.
async fn drive_host(
    stack: &mut NativeAccountStack,
    mut command: tokio::process::Command,
    platform: &str,
    timeout: Wait,
) -> String {
    use std::{path::Path, process::Stdio};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let mut child = command
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("MP_TEST_NATIVE_DIST_ORIGIN", &stack.origin)
        .env("MP_TEST_NATIVE_AUTH_ORIGIN", &stack.auth_origin)
        .env("MP_TEST_NATIVE_HOST_KEY", &stack.credential.host_key)
        .env(
            "MP_TEST_NATIVE_HOST_SECRET",
            stack.credential.secret.as_str(),
        )
        .env("MP_TEST_NATIVE_APP", &stack.app_ref)
        .env("MP_TEST_NATIVE_CONTACT", CONTACT)
        .env("MP_TEST_NATIVE_PASSWORD", PASSWORD)
        .env(
            "MP_TEST_NATIVE_STORAGE",
            stack.directory.path().join("client-storage"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .unwrap_or_else(|error| panic!("start the {platform} fixture: {error}"));
    let mut input = Some(child.stdin.take().unwrap());
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut diagnostics = Vec::new();
    let mut user = None;
    let status = tokio::time::timeout(timeout, async {
        while let Some(line) = output.next_line().await.unwrap() {
            if line == "native-account-control:code" {
                let code = stack.next_code().await;
                let input = input.as_mut().unwrap();
                input.write_all(code.as_bytes()).await.unwrap();
                input.write_all(b"\n").await.unwrap();
                continue;
            } else if line == "native-account-control:age-registration" {
                stack.age_registration(None);
                input.as_mut().unwrap().write_all(b"ready\n").await.unwrap();
                continue;
            } else if let Some(key) = line.strip_prefix("native-account-control:age-registration:")
            {
                let key = hex::decode(key).expect("hex-encoded Ed25519 public key");
                assert_eq!(key.len(), 32);
                stack.age_registration(Some(&key));
                input.as_mut().unwrap().write_all(b"ready\n").await.unwrap();
                continue;
            } else if let Some(reference) = line.strip_prefix("native-account-control:user:") {
                assert!(PublicIdKind::EndUser.decode(reference).is_some());
                assert!(user.replace(reference.to_owned()).is_none());
                drop(input.take());
                continue;
            }
            #[cfg(feature = "im")]
            if let Some(account) = line.strip_prefix("native-account-control:im-account:") {
                let reference = wire2::native_user_reference(stack, account.parse().unwrap());
                assert!(PublicIdKind::EndUser.decode(&reference).is_some());
                assert!(user.replace(reference).is_none());
                drop(input.take());
                continue;
            }
            diagnostics.push(line);
        }
        child.wait().await.unwrap()
    })
    .await
    .unwrap_or_else(|_| panic!("live {platform} contract timed out"));
    assert!(
        status.success(),
        "{platform} exited with {status}: {}",
        diagnostics.join("\n")
    );
    println!("{}", diagnostics.join("\n"));
    user.expect("host returned the persisted user reference")
}
