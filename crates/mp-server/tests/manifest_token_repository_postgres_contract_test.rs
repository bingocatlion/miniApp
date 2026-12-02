//! PostgreSQL contracts for manifest credentials (CT-31).
#![cfg(feature = "diesel-backend")]

#[cfg(feature = "miniapp-distribution")]
#[path = "support/adapter_startup.rs"]
mod adapter_startup;

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, Duration, TimeZone, Utc};
use diesel::{
    connection::SimpleConnection,
    sql_types::{Binary, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_server::repository::{
    diesel_impl::{
        manifest_token::{ManifestTokenBinding, ManifestTokenRepository, ManifestTokenStatus},
        TenantTx,
    },
    RepositoryError,
};
use uuid::Uuid;

struct Device {
    tenant: Uuid,
    host: Uuid,
    id: Uuid,
}

/// Drives the SDK with a serving process, leased OTP worker, and real PostgreSQL and Redis.
#[cfg(all(
    feature = "miniapp-distribution",
    feature = "miniapp-sdk-oauth",
    feature = "redis-cache"
))]
#[actix_web::test]
async fn should_register_bind_and_sign_in_through_the_live_native_account_stack() {
    use actix_web::{web, App, HttpRequest, HttpResponse, HttpServer};
    use diesel::sql_types::Bool;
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
    use zeroize::Zeroizing;

    const CONTACT: &str = "native-sdk@example.org";
    const PASSWORD: &str = "local-native-sdk-password";
    const DELIVERY_KEY: &str = "local-native-sdk-notify";
    const HOST_KEY_REF: &str = "local:native-sdk-host";
    const TENANT_KEY_REF: &str = "local:native-sdk-tenant";
    const CDN_KEY_REF: &str = "local:native-sdk-cdn";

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
         GRANT mp_auth_app, mp_dist_app, mp_identity_readonly, mp_platform_app TO {role};
         GRANT mp_auth_worker, mp_dist_worker, mp_notify_worker, mp_analytics_worker,
               mp_audit_worker, mp_platform_worker, mp_identity_worker TO {role} WITH INHERIT FALSE, SET TRUE;
         GRANT SELECT ON public.__diesel_schema_migrations TO {role};
         UPDATE mp_identity.host_app SET user_source='native' WHERE id='{host}';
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

    let (codes, mut delivered) = mpsc::unbounded_channel::<Zeroizing<String>>();
    let sink = TcpListener::bind("127.0.0.1:0").unwrap();
    let notification_url = format!("http://{}/email", sink.local_addr().unwrap());
    let gateway =
        HttpServer::new(move || {
            App::new().app_data(web::Data::new(codes.clone())).route(
            "/email",
            web::post().to(
                |request: HttpRequest,
                 body: web::Json<Value>,
                 codes: web::Data<mpsc::UnboundedSender<Zeroizing<String>>>| async move {
                    assert_eq!(
                        request.headers().get("Authorization").unwrap().to_str().unwrap(),
                        format!("Bearer {DELIVERY_KEY}")
                    );
                    assert_eq!(body["destination"], CONTACT);
                    let code = body["code"].as_str().unwrap();
                    assert!(code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()));
                    codes.send(Zeroizing::new(code.to_owned())).unwrap();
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
    let mut process = adapter_startup::spawn_server(
        directory.path(),
        database.as_str(),
        port,
        &[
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
            ("NATIVE_OTP_EMAIL_URL", &notification_url),
            ("NATIVE_OTP_SMS_URL", &notification_url),
            ("NATIVE_OTP_DELIVERY_BEARER", DELIVERY_KEY),
        ],
    );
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
        App::new().service(web::scope("/oauth2").default_service(web::post().to(
            move |request: HttpRequest, body: web::Bytes| {
                let mut forward = client
                    .post(format!("{backend}{}", request.path()))
                    .header("Host", "127.0.0.1");
                for name in [
                    "authorization",
                    "content-type",
                    "x-host-key",
                    "x-host-ts",
                    "x-host-sign",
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
                    HttpResponse::build(status)
                        .content_type("application/json")
                        .body(reply.bytes().await.unwrap())
                }
            },
        )))
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let auth_handle = auth.handle();
    actix_web::rt::spawn(auth);

    let sdk = MpSdkBuilder::new(MpConfig {
        host_key: credential.host_key,
        host_secret: credential.secret,
        base_url: origin,
        storage_root: directory.path().join("sdk"),
    })
    .auth_issuer(auth_origin)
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
    let code = tokio::time::timeout(Wait::from_secs(8), delivered.recv())
        .await
        .expect("worker delivered registration code")
        .unwrap();
    let user = account
        .register(CONTACT, NativeLoginIdKind::Email, PASSWORD, &code)
        .await
        .unwrap();
    let launch = sdk.prepare_launch(&app_ref).await.unwrap();
    let ticket = launch
        .ticket
        .expect("production distribution issued a launch ticket");
    let bound = sdk
        .bind_app(
            &app_ref,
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
    assert!(sdk.verify_launch_ticket(&ticket, &app_ref).is_err());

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
    // Age the already-consumed test challenge across the shared contact cooldown without sleeping a minute.
    let changed = diesel::sql_query("UPDATE mp_auth.native_otp_challenge SET created_at=created_at-interval '2 minutes', expires_at=expires_at-interval '2 minutes', consumed_at=consumed_at-interval '2 minutes' WHERE tenant_id=$1 AND purpose='register' AND consumed_at IS NOT NULL")
        .bind::<SqlUuid, _>(tenant).execute(&mut admin).unwrap();
    assert_eq!(changed, 1);
    assert_eq!(
        account
            .request_code(CONTACT, NativeOtpPurpose::Login)
            .await
            .unwrap(),
        Wait::from_secs(600)
    );
    let code = tokio::time::timeout(Wait::from_secs(8), delivered.recv())
        .await
        .expect("worker delivered sign-in code")
        .unwrap();
    assert_eq!(
        account
            .login(CONTACT, NativeLoginProof::Otp(&code))
            .await
            .unwrap(),
        user
    );
    sdk.on_host_logout().await.unwrap();
    assert_eq!(sdk.readiness().account, AccountState::Unbound);

    let durable = diesel::sql_query(
        "SELECT (SELECT count(*) = 1 FROM mp_auth.mp_user WHERE tenant_id=$1 AND source='native' AND user_ref=$2)
            AND (SELECT count(*) = 2 AND bool_and(consumed_at IS NOT NULL) FROM mp_auth.native_otp_challenge WHERE tenant_id=$1)
            AND (SELECT count(*) = 6 AND bool_and(revoked_at IS NOT NULL) FROM mp_auth.device_session WHERE tenant_id=$1)
            AND NOT EXISTS (SELECT 1 FROM mp_auth.device_key WHERE tenant_id=$1 AND user_id IS NOT NULL) AS ok"
    ).bind::<SqlUuid,_>(tenant).bind::<Text,_>(&user).get_result::<Durable>(&mut admin).unwrap();
    assert!(
        durable.ok,
        "account creation, code consumption and session revocation must be durable"
    );
    sdk.shutdown().await.unwrap();
    process.kill().await.unwrap();
    auth_handle.stop(false).await;
    gateway_handle.stop(false).await;
}

/// The served distribution scope claims the manifest route and rejects requests without a token.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_require_manifest_token_on_the_served_distribution_route() {
    use actix_web::{http::header::CACHE_CONTROL, test, App};
    use mp_server::{roles::Surface, surfaces};
    use std::collections::BTreeSet;

    let app = test::init_service(App::new().configure(|cfg| {
        surfaces::configure(
            cfg,
            &BTreeSet::from([Surface::Dist]),
            &surfaces::SurfaceChains::offline(),
            surfaces::mount_all,
        );
    }))
    .await;
    let request = test::TestRequest::get()
        .uri("/v1/dist/apps/fixture/manifest")
        .to_request();
    let response = test::call_service(&app, request).await;
    assert_eq!(response.status().as_u16(), 401);
    assert_eq!(response.headers().get(CACHE_CONTROL).unwrap(), "no-store");
    let body: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 3404);
}

/// Seed a real miniapp and canonical artifact for the production manifest route.
#[cfg(feature = "miniapp-distribution")]
fn seed_manifest_release(
    admin: &mut PgConnection,
    device: &Device,
    app: Uuid,
    slot: &str,
    code: i64,
    minimum: &str,
) -> mp_server::storage::ObjectKey {
    use mp_server::storage::ObjectKey;

    let org = Uuid::new_v4();
    let owner = 100_000 + code;
    let artifact = Uuid::new_v4();
    let version = Uuid::new_v4();
    let tenant = device.tenant;
    let host = device.host;
    let key = ObjectKey::package(tenant, app, version);
    if slot == "stable" {
        admin
            .batch_execute(&format!(
                "INSERT INTO public.users(id, tenant_id, username, email, password_hash)
                 VALUES ({owner}, '{tenant}', '{app}', '{app}@example.test', 'fixture');
                 INSERT INTO mp_developer.developer_org(id, tenant_id, org_ref, name, owner_user_id)
                 SELECT '{org}', '{tenant}', 'org-{app}', 'Org {code}', id FROM public.users
                   WHERE tenant_id = '{tenant}' AND username = '{app}';
                 INSERT INTO mp_miniapp.miniapp
                   (id, tenant_id, org_id, app_id, app_alias, name, state, listing, capabilities, approved_scopes)
                 VALUES ('{app}', '{tenant}', '{org}', 'mp_app_{code}', 'alias_{code}',
                         'Default name {code}', 'active', 'listed', '[\"file\"]', ARRAY['openid']);
                 INSERT INTO mp_miniapp.miniapp_i18n(miniapp_id, locale, name)
                 VALUES ('{app}', 'en-US', 'English name'), ('{app}', 'zh-CN', '中文名称');
                 INSERT INTO mp_release.miniapp_host_binding(tenant_id, miniapp_id, host_app_id, state)
                 VALUES ('{tenant}', '{app}', '{host}', 'approved');"
            ))
            .unwrap();
    }
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_miniapp.package_artifact
               (id, tenant_id, miniapp_id, storage_key, sha256, size_bytes, main_size_bytes,
                file_count, app_config, pages, uploaded_by)
             VALUES ('{artifact}', '{tenant}', '{app}', '{}', decode(repeat('a',64),'hex'),
                     8, 8, 1, '{{\"app\":{{\"ext\":{{\"minDiminaVersion\":\"{minimum}\"}}}}}}',
                     ARRAY['pages/index'], 1);
             INSERT INTO mp_miniapp.miniapp_version
               (id, tenant_id, miniapp_id, version_name, package_id, state, submitted_by)
             VALUES ('{version}', '{tenant}', '{app}', 'v{code}', '{artifact}', 'online', 1);
             INSERT INTO mp_release.release
               (tenant_id, miniapp_id, version_id, version_code, slot, state, ratio, created_by)
             VALUES ('{tenant}', '{app}', '{version}', {code}, '{slot}', 'active', 100, 1);",
            key.as_str()
        ))
        .unwrap();
    key
}

/// Build the runtime used by the serving binary, with a restricted PostgreSQL login.
#[cfg(feature = "miniapp-distribution")]
fn manifest_runtime(
    pool: mp_server::db::DbPool,
    signer: mp_server::storage::CdnSigner,
    metrics: std::sync::Arc<mp_server::monitoring::SystemMetrics>,
) -> mp_server::surfaces::manifest::ManifestRuntime {
    use mp_server::{
        services::snapshot_reader::SnapshotReader,
        surfaces::{manifest::ManifestRuntime, manifest_token::ManifestTokenVerifier},
        worker::SystemClock,
    };

    ManifestRuntime::new(
        ManifestTokenVerifier::new(pool.clone(), std::sync::Arc::new(SystemClock)),
        SnapshotReader::new(pool),
        signer,
        metrics,
    )
}

/// Mount only the production distribution surface.
#[cfg(feature = "miniapp-distribution")]
fn mount_distribution(cfg: &mut actix_web::web::ServiceConfig) {
    use mp_server::{roles::Surface, surfaces};
    surfaces::configure(
        cfg,
        &std::collections::BTreeSet::from([Surface::Dist]),
        &surfaces::SurfaceChains::offline(),
        surfaces::mount_all,
    );
}

/// The production route resolves an alias and issues a scoped ticket with runtime policy.
#[cfg(feature = "miniapp-distribution")]
#[tokio::test]
async fn should_authorize_alias_launch_with_ticket_and_runtime_settings() {
    use mp_kernel::{
        host_key::{derive_sign_key, GeneratedHostKey},
        ids::PublicIdKind,
    };
    use mp_server::{
        repository::diesel_impl::launch_ticket::LaunchTicketRepository,
        security::{
            host_signature::{sign, HostSignatureRequest},
            kms::{KmsEnvelope, LocalKmsEnvelope},
        },
    };
    use serde_json::{json, Value};
    const PATH: &str = "/v1/dist/launch:check";
    const KEY_REF: &str = "local:launch-route";

    let initialized = adapter_startup::serving_database("launch_process");
    let mut database = reqwest::Url::parse(&initialized).unwrap();
    let admin_url = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
    database.set_username(admin_url.username()).unwrap();
    database.set_password(admin_url.password()).unwrap();
    let mut admin = PgConnection::establish(database.as_str()).unwrap();
    let role = format!("launch_process_{}", Uuid::now_v7().simple());
    database.set_username(&role).unwrap();
    database.set_password(None).unwrap();
    let tenant = seed_device(&mut admin, "launch-process");
    let foreign = seed_device(&mut admin, "launch-foreign-device");
    let quota_device = seed_peer(&mut admin, &tenant);
    let app_id = Uuid::new_v4();
    let public_id = PublicIdKind::MiniApp.encode(app_id.as_u128());
    seed_manifest_release(&mut admin, &tenant, app_id, "stable", 4700, "1.8.0");
    let candidate = seed_manifest_release(&mut admin, &tenant, app_id, "candidate", 4701, "2.0.0");
    let tenant_id = tenant.tenant;
    admin.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_dist_app, mp_identity_readonly TO {role};
         GRANT SELECT ON public.__diesel_schema_migrations TO {role};
         UPDATE mp_miniapp.miniapp SET app_id = '{public_id}' WHERE id = '{app_id}';
         INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id, allowed_domains)
         VALUES ('{tenant_id}', '{app_id}', 'production', 'launch-production',
                 '{{\"request\":[\"api.example.test\"]}}'),
                ('{tenant_id}', '{app_id}', 'sandbox', 'launch-sandbox',
                 '{{\"request\":[\"sandbox.example.test\"]}}');"
    )).unwrap();
    diesel::sql_query(
        "UPDATE mp_miniapp.package_artifact
            SET app_config = jsonb_set(app_config, '{app,entryPagePath}', to_jsonb('pages/candidate'::text))
          WHERE storage_key = $1",
    )
    .bind::<Text, _>(candidate.as_str())
    .execute(&mut admin)
    .unwrap();
    let app_denials = [
        (
            4710,
            "suspended",
            "platform_offline",
            true,
            "suspended",
            "keep",
        ),
        (4711, "tombstoned", "listed", true, "delisted", "uninstall"),
        (
            4712,
            "active",
            "tenant_offline",
            true,
            "delisted",
            "uninstall",
        ),
        (
            4713,
            "active",
            "platform_offline",
            true,
            "delisted",
            "uninstall",
        ),
        (4714, "active", "delisted", true, "delisted", "keep"),
        (4715, "active", "unlisted", true, "delisted", "keep"),
        (4716, "active", "listed", false, "host_not_bound", "keep"),
    ];
    for (code, state, listing, bound, _, _) in app_denials {
        let app = Uuid::new_v4();
        seed_manifest_release(&mut admin, &tenant, app, "stable", code, "1.8.0");
        admin
            .batch_execute(&format!(
            "UPDATE mp_miniapp.miniapp SET state='{state}', listing='{listing}' WHERE id='{app}';"
        ))
            .unwrap();
        if !bound {
            admin
                .batch_execute(&format!(
                    "DELETE FROM mp_release.miniapp_host_binding WHERE miniapp_id='{app}';"
                ))
                .unwrap();
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let kms_file = directory.path().join("kms.key");
    std::fs::write(&kms_file, [0x53; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_file).unwrap();
    let cdn_envelope = directory.path().join("cdn.envelope");
    let cdn_key_ref = "local:launch-manifest-cdn";
    std::fs::write(
        &cdn_envelope,
        kms.wrap(cdn_key_ref, &[0x72; 32]).await.unwrap(),
    )
    .unwrap();
    let host_key = GeneratedHostKey::generate().unwrap();
    let sign_key = derive_sign_key(&host_key.host_key, &host_key.secret);
    let wrapped = kms.wrap(KEY_REF, sign_key.as_slice()).await.unwrap();
    diesel::sql_query(
        "INSERT INTO mp_identity.host_app_key (host_app_id,host_key,secret_hash,sign_key_enc)
         VALUES ($1,$2,'fixture',$3)",
    )
    .bind::<SqlUuid, _>(tenant.host)
    .bind::<Text, _>(&host_key.host_key)
    .bind::<Binary, _>(&wrapped)
    .execute(&mut admin)
    .unwrap();
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let settings = vec![
        ("KMS_BACKEND", "local"),
        ("KMS_LOCAL_KEY_FILE", kms_file.to_str().unwrap()),
        ("KMS_HOST_KEY_WRAP_REF", KEY_REF),
        ("MANIFEST_CDN_BASE", "https://cdn.example.test/dist"),
        ("CDN_SIGN_KEY_REF", cdn_key_ref),
        ("CDN_SIGN_KEY_ENVELOPE_FILE", cdn_envelope.to_str().unwrap()),
        ("MONITORING_ENABLED", "true"),
    ];
    #[cfg(feature = "redis-cache")]
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    #[cfg(feature = "redis-cache")]
    let namespace = format!("mp:launch-route:{}:", Uuid::now_v7());
    #[cfg(feature = "redis-cache")]
    let settings = {
        let mut settings = settings;
        settings.extend([
            ("CACHE_BACKEND", "redis"),
            ("REDIS_URL", redis_url.as_str()),
            ("REDIS_KEY_PREFIX", namespace.as_str()),
            ("HTTP_RATE_LIMIT_BACKEND", "redis"),
            ("HTTP_RATE_LIMIT_REDIS_URL", redis_url.as_str()),
        ]);
        settings
    };
    let mut server =
        adapter_startup::spawn_server(directory.path(), database.as_str(), port, &settings);
    let origin = format!("http://127.0.0.1:{port}");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(12), async {
        loop {
            assert!(
                server.try_wait().unwrap().is_none(),
                "launch process exited: {}",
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
            tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        }
    })
    .await
    .unwrap();
    let send = |app: &str, device: Uuid, dimina: &str, offset: i64| {
        let device_ref = PublicIdKind::DeviceKey.encode(device.as_u128());
        let body = json!({"app_id":app,"device_key_ref": device_ref, "request_id": Uuid::now_v7()})
            .to_string();
        let timestamp = (Utc::now().timestamp() + offset).to_string();
        let signature = sign(
            &sign_key,
            &HostSignatureRequest {
                method: "POST",
                path: PATH,
                query: "",
                timestamp: &timestamp,
                body: body.as_bytes(),
            },
        )
        .unwrap();
        client
            .post(format!("{origin}{PATH}"))
            .header("content-type", "application/json")
            .header("x-host-key", &host_key.host_key)
            .header("x-host-ts", timestamp)
            .header("x-host-sign", signature)
            .header("x-dimina-version", dimina)
            .body(body)
            .send()
    };
    let response = send("alias_4700", tenant.id, "1.8.0", 0).await.unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let data = response.json::<Value>().await.unwrap()["data"].clone();
    assert_eq!(data["allowed"], true);
    assert_eq!(data["app_id"], public_id);
    assert_eq!(data["path"], "pages/index");
    assert_eq!(data["version_code"], 4700);
    assert_eq!(data["version_name"], "v4700");
    assert_eq!(data["capabilities"], json!(["file"]));
    assert_eq!(data["scopes"], json!(["openid"]));
    assert_eq!(
        data["allowed_domains"],
        json!({
            "request": ["api.example.test"], "upload": [], "download": [], "socket": []
        })
    );
    let ticket = data["launch_ticket"].as_str().unwrap();
    let binding =
        LaunchTicketRepository::lookup(&mut admin, tenant.tenant, tenant.id, ticket, Utc::now())
            .unwrap()
            .unwrap();
    assert_eq!(binding.miniapp_id, app_id);
    let expiry = DateTime::parse_from_rfc3339(data["ticket_expires_at"].as_str().unwrap()).unwrap();
    assert_eq!(
        expiry.timestamp_millis(),
        binding.expires_at.timestamp_millis()
    );
    assert!((86_390..=86_400).contains(&(expiry.to_utc() - Utc::now()).num_seconds()));
    #[cfg(feature = "redis-cache")]
    {
        let mut redis = mp_infra::redis_state::RedisStateClient::open(&redis_url)
            .unwrap()
            .connect()
            .unwrap();
        let key = format!("{namespace}dimina:{}", tenant.id);
        assert_eq!(
            redis.get_bytes(&key).unwrap().as_deref(),
            Some(b"1.8.0".as_slice())
        );
        assert!((2_591_990..=2_592_000).contains(&redis.ttl(&key).unwrap()));
        let manifest = ManifestTokenRepository::issue(
            &mut admin,
            tenant.tenant,
            tenant.host,
            tenant.id,
            Utc::now(),
        )
        .unwrap();
        let response = client
            .get(format!("{origin}/v1/dist/apps/alias_4700/manifest"))
            .query(&[("mt", manifest.token.expose())])
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let body = response.json::<Value>().await.unwrap();
        assert_eq!(status, 200, "manifest code: {}", body["code"]);
        assert_eq!(body["data"]["versionCode"], 4700);
    }
    let candidate = send("alias_4700", tenant.id, "2.0.0", 0).await.unwrap();
    assert_eq!(candidate.status().as_u16(), 200);
    let candidate = candidate.json::<Value>().await.unwrap()["data"].clone();
    assert_eq!(candidate["path"], "pages/candidate");
    assert_eq!(candidate["version_code"], 4701);
    assert_eq!(candidate["version_name"], "v4701");
    for (code, _, _, _, reason, action) in app_denials {
        let response = send(&format!("alias_{code}"), tenant.id, "1.8.0", 0)
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(
            response.json::<Value>().await.unwrap()["data"],
            json!({"allowed":false,"reason":reason,"action":action,"launch_ticket":null})
        );
    }
    for (app, device, version, offset, status, reason) in [
        ("alias_4700", tenant.id, "1.7.0", 0, 200, "dimina_too_old"),
        ("missing_alias", tenant.id, "1.8.0", 0, 200, "delisted"),
        ("alias_4700", foreign.id, "1.8.0", 0, 401, "device_unknown"),
        ("alias_4700", tenant.id, "1.8.0", -600, 401, "stale"),
    ] {
        let response = send(app, device, version, offset).await.unwrap();
        assert_eq!(response.status().as_u16(), status);
        let body: Value = response.json().await.unwrap();
        if status == 200 {
            assert_eq!(body["data"]["allowed"], false);
            assert_eq!(body["data"]["reason"], reason);
            assert!(body["data"]["launch_ticket"].is_null());
        } else {
            assert_eq!(body["code"], if reason == "stale" { 3401 } else { 3400 });
            assert_eq!(body["details"]["reason"], reason);
        }
    }
    for index in 0..30 {
        let response = send("missing_alias", quota_device, "1.8.0", 0)
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200, "quota request {index}");
        assert!(!response.json::<Value>().await.unwrap()["data"]["allowed"]
            .as_bool()
            .unwrap());
    }
    let limited = send("missing_alias", quota_device, "1.8.0", 0)
        .await
        .unwrap();
    assert_eq!(limited.status().as_u16(), 429);
    assert_eq!(limited.headers()["ratelimit-limit"], "30");
    let retry_after: u64 = limited.headers()["retry-after"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=60).contains(&retry_after));
    assert_eq!(limited.json::<Value>().await.unwrap()["code"], 1005);
    assert_eq!(
        send("alias_4716", tenant.id, "1.8.0", 0)
            .await
            .unwrap()
            .status()
            .as_u16(),
        200,
    );
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state='suspended' WHERE id='{tenant_id}'"
        ))
        .unwrap();
    let response = send("missing_alias", tenant.id, "1.8.0", 0).await.unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(
        body["data"],
        json!({"allowed":false,"reason":"suspended","action":"keep","launch_ticket":null})
    );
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
    for (allowed, reason, count) in [
        (true, "allowed", 2),
        (false, "delisted", 36),
        (false, "suspended", 2),
        (false, "host_not_bound", 2),
        (false, "dimina_too_old", 1),
    ] {
        let line =
            format!("mp_launch_check_total{{allowed=\"{allowed}\",reason=\"{reason}\"}} {count}");
        assert!(metrics.lines().any(|sample| sample == line), "{line}");
    }
    server.kill().await.unwrap();
}

/// MF-07 and MF-17 exercise real tenant scoping and a signed package served by the origin.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_serve_scoped_manifest_and_download_its_package() {
    use actix_web::{http::header, test, web, App};
    use mp_server::{
        config::{AppConfig, BucketConfig, BucketPolicy, FileSystemConfig},
        db::DbPool,
        monitoring::SystemMetrics,
        storage::FileStorage,
        surfaces::manifest::delivery_signer,
    };
    use std::sync::Arc;

    let (mut admin, url) = fixture_url("manifest_origin");
    let device = seed_device(&mut admin, "manifest-origin");
    let other = seed_device(&mut admin, "manifest-foreign");
    let miniapp = Uuid::new_v4();
    let key = seed_manifest_release(&mut admin, &device, miniapp, "stable", 2100, "1.8.0");
    let cold_app = Uuid::new_v4();
    let cold_key = seed_manifest_release(&mut admin, &device, cold_app, "stable", 2200, "1.8.0");
    let candidate_key =
        seed_manifest_release(&mut admin, &device, cold_app, "candidate", 2201, "1.8.0");
    seed_manifest_release(&mut admin, &other, Uuid::new_v4(), "stable", 2300, "1.8.0");
    let suspended = Uuid::new_v4();
    let unbound = Uuid::new_v4();
    let unlisted = Uuid::new_v4();
    let tombstoned = Uuid::new_v4();
    let delisted = Uuid::new_v4();
    for (id, code) in [
        (suspended, 2400),
        (unbound, 2500),
        (unlisted, 2600),
        (tombstoned, 2700),
        (delisted, 2800),
    ] {
        seed_manifest_release(&mut admin, &device, id, "stable", code, "1.8.0");
    }
    admin.batch_execute(&format!(
        "UPDATE mp_miniapp.miniapp SET state = 'suspended', listing = 'delisted' WHERE id = '{suspended}';
         UPDATE mp_miniapp.miniapp SET state = 'tombstoned' WHERE id = '{tombstoned}';
         UPDATE mp_miniapp.miniapp SET listing = 'unlisted' WHERE id = '{unlisted}';
         UPDATE mp_miniapp.miniapp SET listing = 'platform_offline' WHERE id = '{delisted}';
         DELETE FROM mp_release.miniapp_host_binding WHERE miniapp_id IN ('{unbound}', '{unlisted}');
         UPDATE public.tenants SET default_locale = 'en-US' WHERE id = '{}';
         UPDATE mp_miniapp.package_artifact
           SET app_config = jsonb_set(app_config, '{{app,entryPagePath}}', to_jsonb('pages/candidate'::text)),
               pages = ARRAY['pages/index', 'pages/candidate']
           WHERE storage_key = '{}';",
        device.tenant,
        candidate_key.as_str(),
    )).unwrap();
    let android = seed_peer(&mut admin, &device);
    let harmony = Uuid::new_v4();
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET platforms = ARRAY['ios', 'android', 'harmony'] WHERE id = '{}';
         UPDATE mp_auth.device_key SET platform = 'android' WHERE id = '{android}';
         INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key, platform)
         VALUES ('{harmony}', '{}', '{}', decode(repeat('e',64),'hex'), decode(repeat('f',64),'hex'), 'harmony');",
            device.host, device.tenant, device.host,
        ))
        .unwrap();
    let pool = DbPool::builder()
        .max_size(4)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let issue = |id| {
        ManifestTokenRepository::issue(
            &mut pool.get().unwrap(),
            device.tenant,
            device.host,
            id,
            Utc::now(),
        )
        .unwrap()
    };
    let issued = issue(device.id);
    let android_token = issue(android);
    let harmony_token = issue(harmony);
    let scratch = tempfile::tempdir().unwrap();
    let settings = AppConfig::load_from(
        scratch.path(),
        &[
            (
                "APP__STORAGE_TRANSFER__BASE_URL".into(),
                "https://origin.example.test".into(),
            ),
            ("APP__STORAGE_TRANSFER__SIGNING_KEY".into(), "s".repeat(64)),
        ]
        .into_iter()
        .collect(),
    )
    .unwrap();
    let mut filesystem = FileSystemConfig::default();
    filesystem.local.base_path = scratch.path().join("storage").display().to_string();
    filesystem.local.buckets.push(BucketConfig {
        name: settings.dist.package_bucket.clone(),
        policy: BucketPolicy::Private,
    });
    let storage = FileStorage::new(&filesystem, &settings.storage_transfer).unwrap();
    let backend = storage.backend();
    backend.init().await.unwrap();
    for key in [key, cold_key, candidate_key] {
        backend
            .upload(
                &settings.dist.package_bucket,
                key.as_str(),
                b"zip-data".to_vec(),
                None,
            )
            .await
            .unwrap();
    }
    let signer = delivery_signer(&settings.dist, backend, None)
        .await
        .unwrap();
    let metrics = Arc::new(SystemMetrics::default());
    let runtime = web::Data::new(manifest_runtime(pool, signer, metrics.clone()));
    let app = test::init_service(
        App::new()
            .app_data(runtime)
            .configure(mount_distribution)
            .configure(|cfg| storage.configure_transfer(cfg)),
    )
    .await;
    let token = issued.token.expose();
    for (id, query, expected_name) in [
        ("alias_2100", "&lang=zh-CN&ts=bad&sign=bad", "中文名称"),
        ("mp_app_2100", "&lang=unsupported", "English name"),
    ] {
        let request = test::TestRequest::get()
            .uri(&format!("/v1/dist/apps/{id}/manifest?mt={token}{query}"))
            .insert_header((header::ACCEPT_LANGUAGE, "en-US"))
            .insert_header(("X-Dimina-Version", "0.1.0"))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert!(!response.headers().contains_key(header::VARY));
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["code"], 0);
        let data = &body["data"];
        assert_eq!(data["schema_version"], 1);
        assert_eq!(data["appId"], id);
        assert_eq!(data["name"], expected_name);
        assert_eq!(data["path"], "pages/index");
        assert_eq!(data["versionCode"], 2100);
        assert_eq!(data["versionName"], "v2100");
        assert_eq!(data["minDimina"], "1.8.0");
        assert_eq!(data["size"], 8);
        assert_eq!(data["sha256"], "a".repeat(64));
        assert_eq!(data["capabilities"], serde_json::json!(["file"]));
        assert_eq!(data["scopes"], serde_json::json!(["openid"]));
        assert!(data.get("webBaseUrl").is_none());
        let download = reqwest::Url::parse(data["packageUrl"].as_str().unwrap()).unwrap();
        assert_eq!(download.host_str(), Some("origin.example.test"));
        let request = test::TestRequest::get()
            .uri(&format!(
                "{}?{}",
                download.path(),
                download.query().unwrap()
            ))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(test::read_body(response).await.as_ref(), b"zip-data");
    }
    let metrics = actix_web::body::to_bytes(metrics.metrics_endpoint().await.into_body())
        .await
        .unwrap();
    assert!(std::str::from_utf8(&metrics)
        .unwrap()
        .contains("mp_dimina_version_missing_total 2\n"));

    for (platform, token, path) in [
        ("android", android_token, ""),
        ("harmony", harmony_token, "pages/index"),
    ] {
        let request = test::TestRequest::get()
            .uri(&format!(
                "/v1/dist/apps/alias_2100/manifest?mt={}",
                token.token.expose()
            ))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), 200, "{platform}");
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["data"]["path"], path, "{platform} cold-start entry");
    }

    for (id, code, reason) in [
        ("alias_2300", 3000, None),
        ("alias_2400", 3001, None),
        ("alias_2500", 3302, Some("host_not_bound")),
        ("alias_2600", 3302, Some("not_released")),
        ("alias_2700", 3000, None),
        ("alias_2800", 3301, None),
    ] {
        let request = test::TestRequest::get()
            .uri(&format!("/v1/dist/apps/{id}/manifest?mt={token}"))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert!(!response.status().is_success());
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["code"], code, "{id}");
        assert_eq!(body["details"]["reason"].as_str(), reason);
    }
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state = 'suspended' WHERE id = '{}'",
            device.tenant
        ))
        .unwrap();
    let request = test::TestRequest::get()
        .uri(&format!("/v1/dist/apps/alias_2400/manifest?mt={token}"))
        .to_request();
    let response = test::call_service(&app, request).await;
    assert!(!response.status().is_success());
    let body: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 3301);
    let cold_manifest = || {
        test::TestRequest::get()
            .uri(&format!("/v1/dist/apps/alias_2200/manifest?mt={token}"))
            .to_request()
    };
    let response = test::call_service(&app, cold_manifest()).await;
    let body: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 3301);
    admin
        .batch_execute(&format!(
            "UPDATE public.tenants SET state = 'active' WHERE id = '{}'",
            device.tenant
        ))
        .unwrap();
    let resumed = test::call_service(&app, cold_manifest()).await;
    let status = resumed.status().as_u16();
    let body: serde_json::Value = test::read_body_json(resumed).await;
    assert_eq!(status, 200, "resumed manifest response: {body}");
    assert_eq!(body["data"]["versionCode"], 2201);
    assert_eq!(body["data"]["path"], "pages/candidate");
}

/// MF-10 through MF-12 exercise Web paths and trusted Redis versions through the served route.
#[cfg(feature = "redis-cache")]
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_apply_reported_dimina_and_sign_web_assets_through_cdn() {
    use actix_web::{http::header::CACHE_CONTROL, test, web, App};
    use mp_infra::cache::{CacheClient, CacheKeyspace};
    use mp_server::{
        config::{DistConfig, FileSystemConfig},
        db::DbPool,
        monitoring::SystemMetrics,
        security::kms::{KmsEnvelope, LocalKmsEnvelope},
        storage::{create_storage_backend, CdnSigner},
        surfaces::manifest::delivery_signer,
    };
    use std::sync::Arc;

    let (mut admin, url) = fixture_url("manifest_web");
    let device = seed_device(&mut admin, "manifest-web");
    admin
        .batch_execute(&format!(
            "UPDATE mp_identity.host_app SET platforms = ARRAY['web'] WHERE id = '{}';
         UPDATE mp_auth.device_key SET platform = 'web' WHERE id = '{}';",
            device.host, device.id
        ))
        .unwrap();
    let miniapp = Uuid::new_v4();
    let stable = seed_manifest_release(&mut admin, &device, miniapp, "stable", 3100, "1.8.0");
    let candidate = seed_manifest_release(&mut admin, &device, miniapp, "candidate", 3101, "2.0.0");
    let pool = DbPool::builder()
        .max_size(4)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let issued = ManifestTokenRepository::issue(
        &mut pool.get().unwrap(),
        device.tenant,
        device.host,
        device.id,
        Utc::now(),
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let kms_key = scratch.path().join("kms.key");
    std::fs::write(&kms_key, [0x61; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    let envelope_path = scratch.path().join("cdn.envelope");
    let key_ref = "local:manifest-test";
    let key_bytes = [0x95; 32];
    std::fs::write(&envelope_path, kms.wrap(key_ref, &key_bytes).await.unwrap()).unwrap();
    let base = "https://cdn.example.test/dist";
    let config = DistConfig {
        manifest_cdn_base: Some(base.into()),
        cdn_sign_key_ref: Some(key_ref.into()),
        cdn_sign_key_envelope_file: Some(envelope_path),
        ..DistConfig::default()
    };
    let backend = create_storage_backend(&FileSystemConfig::default());
    assert!(delivery_signer(&config, backend.clone(), None)
        .await
        .is_err());
    let signer = delivery_signer(&config, backend.clone(), Some(&kms))
        .await
        .unwrap();
    let verifier = CdnSigner::new(base, &key_bytes).unwrap();
    let redis = CacheClient::open(
        &std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture"),
        CacheKeyspace::new(
            "test",
            Some(&format!("mp:manifest-route:{}:", Uuid::new_v4())),
        )
        .unwrap(),
    )
    .unwrap();
    let runtime = manifest_runtime(pool.clone(), signer, Arc::new(SystemMetrics::default()))
        .with_redis(redis.clone());
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(runtime))
            .configure(mount_distribution),
    )
    .await;
    let token = issued.token.expose();
    let mut connection = redis.connect().await.unwrap();
    let version_key = format!("mp:dimina:{}", device.id);
    let request = || {
        test::TestRequest::get()
            .uri(&format!(
                "/v1/dist/apps/alias_3100/manifest?mt={token}&dimina=9.9.9"
            ))
            .insert_header(("X-Dimina-Version", "9.9.9"))
            .to_request()
    };
    for (reported, code, key) in [
        (None, 3101, &candidate),
        (Some("1.8.0"), 3100, &stable),
        (Some("2.0.0"), 3101, &candidate),
    ] {
        if let Some(reported) = reported {
            connection
                .set(&version_key, reported.as_bytes(), Some(30))
                .await
                .unwrap();
        }
        let response = test::call_service(&app, request()).await;
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.headers().get(CACHE_CONTROL).unwrap(), "no-store");
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["data"]["versionCode"], code);
        let package_url = body["data"]["packageUrl"].as_str().unwrap();
        assert!(verifier.verify(package_url));
        let url = reqwest::Url::parse(package_url).unwrap();
        assert!(url.path().ends_with(key.as_str()));
        let web_url = body["data"]["webBaseUrl"].as_str().unwrap();
        assert!(web_url.ends_with(&format!(
            "{}/web/",
            key.as_str().strip_suffix(".zip").unwrap()
        )));
        assert!(verifier.verify_prefix(&format!("{web_url}pages/index.html")));
        let package_exp = url
            .query_pairs()
            .find(|(name, _)| name == "exp")
            .unwrap()
            .1
            .parse::<i64>()
            .unwrap();
        let now = Utc::now().timestamp();
        assert!((599..=660).contains(&(package_exp - now)));
        let web_exp = reqwest::Url::parse(web_url)
            .unwrap()
            .path_segments()
            .unwrap()
            .skip_while(|part| *part != "_s")
            .nth(1)
            .unwrap()
            .parse::<i64>()
            .unwrap();
        assert!((86399..=86460).contains(&(web_exp - now)));
    }
    connection
        .set(&version_key, b"1.7.9", Some(30))
        .await
        .unwrap();
    let response = test::call_service(&app, request()).await;
    assert_eq!(response.status().as_u16(), 404);
    assert_eq!(response.headers().get(CACHE_CONTROL).unwrap(), "no-store");
    let body: serde_json::Value = test::read_body_json(response).await;
    assert_eq!(body["code"], 3302);
    assert_eq!(body["details"]["reason"], "dimina_too_old");
    assert_eq!(body["details"]["min_dimina"], "2.0.0");

    let signer = delivery_signer(&DistConfig::default(), backend, None)
        .await
        .unwrap();
    let origin = manifest_runtime(pool, signer, Arc::new(SystemMetrics::default()));
    let origin = test::init_service(
        App::new()
            .app_data(web::Data::new(origin))
            .configure(mount_distribution),
    )
    .await;
    let response = test::call_service(&origin, request()).await;
    assert_eq!(response.status().as_u16(), 503);
    assert_eq!(response.headers().get(CACHE_CONTROL).unwrap(), "no-store");
    let body: serde_json::Value = test::read_body_json(response).await;
    assert!(body.get("data").is_none());
}

/// Exercise the shipping API process and its configured signing dependencies over HTTP.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_serve_manifest_with_configured_signer_in_api_process() {
    use mp_server::{
        security::kms::{KmsEnvelope, LocalKmsEnvelope},
        storage::CdnSigner,
    };
    use std::time::Duration;

    let initialized = adapter_startup::serving_database("manifest_process");
    let mut database = reqwest::Url::parse(&initialized).unwrap();
    let admin_url = reqwest::Url::parse(&pg_test_db::server_url()).unwrap();
    database.set_username(admin_url.username()).unwrap();
    database.set_password(admin_url.password()).unwrap();
    let mut admin = PgConnection::establish(database.as_str()).unwrap();
    let role = format!("manifest_process_{}", Uuid::new_v4().simple());
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_dist_app, mp_identity_readonly TO {role};
         GRANT SELECT ON public.__diesel_schema_migrations TO {role};"
        ))
        .unwrap();
    database.set_username(&role).unwrap();
    database.set_password(None).unwrap();
    let device = seed_device(&mut admin, "manifest-process");
    let key = seed_manifest_release(&mut admin, &device, Uuid::new_v4(), "stable", 4100, "1.8.0");
    let mut serving = PgConnection::establish(database.as_str()).unwrap();
    let issued = ManifestTokenRepository::issue(
        &mut serving,
        device.tenant,
        device.host,
        device.id,
        Utc::now(),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let kms_key = directory.path().join("kms.key");
    let envelope = directory.path().join("cdn.envelope");
    std::fs::write(&kms_key, [0x53; 32]).unwrap();
    let kms = LocalKmsEnvelope::from_file("development", &kms_key).unwrap();
    let base = "https://cdn.example.test/dist";
    let key_ref = "local:manifest-process";
    let signing_key = [0x72; 32];
    std::fs::write(&envelope, kms.wrap(key_ref, &signing_key).await.unwrap()).unwrap();
    let settings = vec![
        ("KMS_BACKEND", "local"),
        ("KMS_LOCAL_KEY_FILE", kms_key.to_str().unwrap()),
        ("MANIFEST_CDN_BASE", base),
        ("CDN_SIGN_KEY_REF", key_ref),
        ("CDN_SIGN_KEY_ENVELOPE_FILE", envelope.to_str().unwrap()),
        ("HTTP_RATE_LIMIT_MAX_REQUESTS", "1"),
    ];
    #[cfg(feature = "redis-cache")]
    let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
    #[cfg(feature = "redis-cache")]
    let namespace = format!("mp:manifest-quota:{}:", Uuid::new_v4());
    #[cfg(feature = "redis-cache")]
    let settings = {
        let mut settings = settings;
        settings.extend([
            ("HTTP_RATE_LIMIT_BACKEND", "redis"),
            ("HTTP_RATE_LIMIT_REDIS_URL", redis_url.as_str()),
            ("REDIS_KEY_PREFIX", namespace.as_str()),
        ]);
        settings
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap();
    let node_count = if cfg!(feature = "redis-cache") { 2 } else { 1 };
    let mut nodes = Vec::with_capacity(node_count);
    for index in 0..node_count {
        let node_dir = directory.path().join(format!("node-{index}"));
        std::fs::create_dir(&node_dir).unwrap();
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut server =
            adapter_startup::spawn_server(&node_dir, database.as_str(), port, &settings);
        let origin = format!("http://127.0.0.1:{port}");
        let live = format!("{origin}/api/v1/health/live");
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                assert!(
                    server.try_wait().unwrap().is_none(),
                    "API exited during startup: {}",
                    std::fs::read_to_string(node_dir.join("stderr.log")).unwrap()
                );
                if client
                    .get(&live)
                    .send()
                    .await
                    .is_ok_and(|response| response.status().is_success())
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(75)).await;
            }
        })
        .await
        .expect("API process did not answer");
        nodes.push((server, format!("{origin}/v1/dist/apps/alias_4100/manifest")));
    }
    let response = client
        .get(&nodes[0].1)
        .query(&[("mt", issued.token.expose())])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["data"]["appId"], "alias_4100");
    let url = body["data"]["packageUrl"].as_str().unwrap();
    assert!(CdnSigner::new(base, &signing_key).unwrap().verify(url));
    assert!(reqwest::Url::parse(url)
        .unwrap()
        .path()
        .ends_with(key.as_str()));

    for request_index in 1..60 {
        let response = client
            .get(&nodes[request_index % node_count].1)
            .query(&[("mt", issued.token.expose())])
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
    }
    let response = client
        .get(&nodes[node_count - 1].1)
        .query(&[("mt", issued.token.expose())])
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status().as_u16(),
        429,
        "the 61st request must be limited"
    );
    assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
    assert_eq!(response.headers().get("ratelimit-limit").unwrap(), "60");
    assert_eq!(response.headers().get("ratelimit-remaining").unwrap(), "0");
    let retry = response
        .headers()
        .get("retry-after")
        .unwrap()
        .to_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!((1..=60).contains(&retry));
    let error: serde_json::Value = response.json().await.unwrap();
    assert_eq!(error["code"], 1005);
    assert_eq!(error["error_key"], "error.rate_limited");
    assert!(mp_server::errors::ErrorCode::RateLimited.retryable());
    for (mut server, _) in nodes {
        server.kill().await.unwrap();
    }
}

/// Verify aggregate quotas across real credentials and source addresses on the catalog route.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_limit_manifest_by_source_and_verified_host() {
    use actix_web::{http::header, test, web, App};
    use mp_server::{
        config::DistConfig,
        db::DbPool,
        middleware::{
            rate_limit::dist_rate_limit::DistRateLimit, HttpRateLimitConfig, HttpRateLimiter,
        },
        monitoring::SystemMetrics,
        storage::CdnSigner,
    };
    use std::sync::Arc;

    let (mut admin, url) = fixture_url("manifest_quota");
    let first = seed_device(&mut admin, "manifest-quota-one");
    let second = seed_device(&mut admin, "manifest-quota-two");
    let peer_device = seed_peer(&mut admin, &first);
    seed_manifest_release(&mut admin, &first, Uuid::new_v4(), "stable", 5100, "1.8.0");
    seed_manifest_release(&mut admin, &second, Uuid::new_v4(), "stable", 5200, "1.8.0");
    let pool = DbPool::builder()
        .max_size(4)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let issue = |tenant, host, device| {
        ManifestTokenRepository::issue(&mut pool.get().unwrap(), tenant, host, device, Utc::now())
            .unwrap()
    };
    let first_token = issue(first.tenant, first.host, first.id);
    let peer_token = issue(first.tenant, first.host, peer_device);
    let other_host_token = issue(second.tenant, second.host, second.id);
    let signer = CdnSigner::new("https://cdn.example.test/dist", &[0x61; 32]).unwrap();
    let metrics = Arc::new(SystemMetrics::default());
    let runtime = manifest_runtime(pool, signer, metrics.clone());
    let quota = DistRateLimit::from_env(
        &DistConfig {
            manifest_rpm_per_ip: 2,
            manifest_rpm_per_host: 3,
            trusted_proxies: "10.0.0.1, 10.0.0.2".into(),
            ..DistConfig::default()
        },
        metrics.clone(),
    )
    .unwrap();
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(runtime))
            .app_data(web::Data::new(quota))
            .wrap(HttpRateLimiter::new(HttpRateLimitConfig {
                max_requests: 1,
                ..HttpRateLimitConfig::default()
            }))
            .configure(mount_distribution),
    )
    .await;

    let a = first_token.token.expose();
    let b = peer_token.token.expose();
    let c = other_host_token.token.expose();
    for (peer, forwarded, token, alias, status, limit, remaining) in [
        // An IP can spend its budget across hosts. Client-supplied forwarding cannot change it.
        (
            "198.51.100.7:5678",
            "192.0.2.1",
            a,
            "alias_5100",
            200,
            "2",
            "1",
        ),
        (
            "198.51.100.7:6789",
            "192.0.2.2",
            c,
            "alias_5200",
            200,
            "2",
            "0",
        ),
        (
            "198.51.100.7:7890",
            "192.0.2.3",
            "invalid",
            "alias_5100",
            429,
            "2",
            "0",
        ),
        // Trusted hops preserve that source even with a forged leftmost address.
        (
            "10.0.0.1:5678",
            "192.0.2.4, 198.51.100.7, 10.0.0.2",
            a,
            "alias_5100",
            429,
            "2",
            "0",
        ),
        // Different sources can independently reach the host. Both tokens share its quota.
        (
            "10.0.0.1:5678",
            "192.0.2.5, 198.51.100.8",
            b,
            "alias_5100",
            200,
            "2",
            "1",
        ),
        (
            "10.0.0.1:5678",
            "192.0.2.6, 198.51.100.9",
            b,
            "alias_5100",
            200,
            "3",
            "0",
        ),
        (
            "10.0.0.1:5678",
            "192.0.2.7, 198.51.100.10",
            a,
            "alias_5100",
            429,
            "3",
            "0",
        ),
        (
            "10.0.0.1:5678",
            "192.0.2.8, 198.51.100.10",
            c,
            "alias_5200",
            200,
            "2",
            "0",
        ),
    ] {
        let request = test::TestRequest::get()
            .uri(&format!("/v1/dist/apps/{alias}/manifest?mt={token}"))
            .peer_addr(peer.parse().unwrap())
            .insert_header(("x-forwarded-for", forwarded))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(
            response.status().as_u16(),
            status,
            "{peer} {forwarded} {alias}"
        );
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(response.headers().get("ratelimit-limit").unwrap(), limit);
        assert_eq!(
            response.headers().get("ratelimit-remaining").unwrap(),
            remaining
        );
        assert_eq!(response.headers().get("ratelimit-reset").unwrap(), "60");
        assert_eq!(
            response.headers().contains_key(header::RETRY_AFTER),
            status == 429
        );
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["code"], if status == 429 { 1005 } else { 0 });
    }

    for status in [404, 429] {
        let request = test::TestRequest::get()
            .uri("/v1/dist/apps/alias_5100/unknown")
            .peer_addr("198.51.100.10:5678".parse().unwrap())
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), status);
        assert_eq!(response.headers().get("ratelimit-limit").unwrap(), "1");
    }
    use std::sync::atomic::Ordering;
    assert_eq!(metrics.rate_limit_hits.load(Ordering::Relaxed), 20);
    assert_eq!(metrics.rate_limit_blocked.load(Ordering::Relaxed), 3);
}

/// MF-08 exercises the real credential decorator on the generated manifest route.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_accept_manifest_with_mt_only_and_ignore_ts_sign() {
    use actix_web::{test, App, HttpMessage, HttpRequest};
    use mp_contract::{
        server::{mount, Handle},
        DistManifestGet, DistManifestGetRequest,
    };
    use mp_server::{
        db::DbPool,
        errors::JsonApiError,
        middleware::{rate_limit::RateLimitCredential, TenantContext},
        surfaces::{
            credentials::{Credential, WithCredential},
            manifest_token::{ManifestDeviceContext, ManifestTokenVerifier},
            Envelope,
        },
        worker::SystemClock,
    };
    use std::sync::Arc;

    #[derive(Clone, Copy)]
    struct Probe {
        tenant: Uuid,
        host: Uuid,
        device: Uuid,
        digest: [u8; 32],
    }
    impl Handle<DistManifestGet> for Probe {
        type Error = JsonApiError;

        /// Check the trusted credential and tenant context passed to a manifest handler.
        async fn handle(
            &self,
            req: HttpRequest,
            _: Vec<String>,
            _: DistManifestGetRequest,
        ) -> Result<serde_json::Value, Self::Error> {
            let headers = req.extensions();
            let credential = headers.get::<Credential>().unwrap();
            assert_eq!(credential.tenant_id, Some(self.tenant));
            let tenant = headers.get::<TenantContext>().unwrap();
            assert_eq!(tenant.tenant_id, self.tenant);
            assert_eq!(tenant.tenant_domain, "manifest-http.example");
            assert!(!tenant.is_system_admin);
            let device = headers.get::<ManifestDeviceContext>().unwrap();
            assert_eq!(device.host_app_id, self.host);
            assert_eq!(device.device_key_id, self.device);
            assert_eq!(device.device_hash, [0xaa; 32]);
            assert_eq!(device.platform.as_deref(), Some("ios"));
            let rate = headers.get::<RateLimitCredential>().unwrap();
            assert!(rate.identifier == hex::encode(self.digest));
            Ok(serde_json::json!({"verified": true}))
        }
    }

    let (mut admin, url) = fixture_url("manifest_http");
    let device = seed_device(&mut admin, "manifest-http");
    let mut conn = PgConnection::establish(url.as_str()).unwrap();
    let issued = ManifestTokenRepository::issue(
        &mut conn,
        device.tenant,
        device.host,
        device.id,
        Utc::now(),
    )
    .unwrap();
    let pool = DbPool::builder()
        .max_size(2)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let verifier = Arc::new(ManifestTokenVerifier::new(pool, Arc::new(SystemClock)));
    let probe = Probe {
        tenant: device.tenant,
        host: device.host,
        device: device.id,
        digest: issued.token.hash(),
    };
    let app = test::init_service(App::new().configure(|cfg| {
        mount::<DistManifestGet, _, _>(cfg, WithCredential::new(probe, verifier.clone()), Envelope);
    }))
    .await;

    for suffix in ["", "&ts=bad-time&sign=bad-signature"] {
        let request = test::TestRequest::get()
            .uri(&format!(
                "/v1/dist/apps/test/manifest?mt={}{suffix}",
                issued.token.expose()
            ))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), 200);
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["data"]["verified"], true);
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while last_used(&mut admin, issued.token.hash()).is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("verified request records usage asynchronously");
}

/// MF-09 preserves the contract reasons through generated routing and the authentication decorator.
#[cfg(feature = "miniapp-distribution")]
#[actix_web::test]
async fn should_reject_manifest_when_mt_revoked_or_expired() {
    use actix_web::{test, App, HttpRequest};
    use mp_contract::{
        server::{mount, Handle},
        DistManifestGet, DistManifestGetRequest,
    };
    use mp_kernel::ids::{OpaqueToken, TokenPrefix};
    use mp_server::{
        db::DbPool,
        errors::JsonApiError,
        surfaces::{credentials::WithCredential, manifest_token::ManifestTokenVerifier, Envelope},
        worker::Clock,
    };
    use std::sync::Arc;

    struct FixedClock(DateTime<Utc>);
    impl Clock for FixedClock {
        /// Return a fixed instant for exact expiration tests.
        fn now(&self) -> DateTime<Utc> {
            self.0
        }
    }
    #[derive(Clone, Copy)]
    struct Probe;
    impl Handle<DistManifestGet> for Probe {
        type Error = JsonApiError;

        /// An invalid credential must never reach the manifest handler.
        async fn handle(
            &self,
            _: HttpRequest,
            _: Vec<String>,
            _: DistManifestGetRequest,
        ) -> Result<serde_json::Value, Self::Error> {
            panic!("invalid credential reached the manifest handler")
        }
    }

    let (mut admin, url) = fixture_url("manifest_http_errors");
    let mut conn = PgConnection::establish(url.as_str()).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let owner = seed_device(&mut admin, "manifest-owner");
    let device_revoked = seed_device(&mut admin, "manifest-device-revoked");
    let host_suspended = seed_device(&mut admin, "manifest-host-suspended");
    let mismatched = seed_device(&mut admin, "manifest-host-mismatch");
    let issue = |conn: &mut PgConnection, device: &Device, at| {
        ManifestTokenRepository::issue(conn, device.tenant, device.host, device.id, at)
            .unwrap()
            .token
    };
    let expired = issue(&mut conn, &owner, now - Duration::days(30));
    let revoked = issue(&mut conn, &owner, now);
    let device_token = issue(&mut conn, &device_revoked, now);
    let host_token = issue(&mut conn, &host_suspended, now);
    let mismatch_token = issue(&mut conn, &mismatched, now);
    let unknown = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let wrong_family = OpaqueToken::generate(TokenPrefix::LaunchTicket).unwrap();

    diesel::sql_query("UPDATE mp_dist.manifest_token SET revoked_at = $1 WHERE token_hash = $2")
        .bind::<Timestamptz, _>(now)
        .bind::<Binary, _>(revoked.hash().as_slice())
        .execute(&mut admin)
        .unwrap();
    admin
        .batch_execute(&format!(
            "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{}';
         UPDATE mp_identity.host_app SET state='suspended' WHERE id='{}';",
            device_revoked.id, host_suspended.host
        ))
        .unwrap();
    diesel::sql_query("UPDATE mp_dist.manifest_token SET host_app_id = $1 WHERE token_hash = $2")
        .bind::<SqlUuid, _>(owner.host)
        .bind::<Binary, _>(mismatch_token.hash().as_slice())
        .execute(&mut admin)
        .unwrap();

    let pool = DbPool::builder()
        .max_size(2)
        .build(diesel::r2d2::ConnectionManager::new(url.as_str()))
        .unwrap();
    let verifier = Arc::new(ManifestTokenVerifier::new(pool, Arc::new(FixedClock(now))));
    let app = test::init_service(App::new().configure(|cfg| {
        mount::<DistManifestGet, _, _>(cfg, WithCredential::new(Probe, verifier.clone()), Envelope);
    }))
    .await;
    for (query, status, code, reason) in [
        (String::new(), 401, 3404, Some("invalid")),
        ("?mt=".into(), 401, 3404, Some("invalid")),
        (
            "?mt=mpmt_invalid&ts=123&sign=x".into(),
            401,
            3404,
            Some("invalid"),
        ),
        (
            format!("?mt={}&%6Dt={}", unknown.expose(), revoked.expose()),
            401,
            3404,
            Some("invalid"),
        ),
        (
            format!("?mt={}", wrong_family.expose()),
            401,
            3404,
            Some("invalid"),
        ),
        (
            format!("?mt={}", unknown.expose()),
            401,
            3404,
            Some("invalid"),
        ),
        (
            format!("?mt={}", expired.expose()),
            401,
            3404,
            Some("expired"),
        ),
        (
            format!("?mt={}", revoked.expose()),
            401,
            3404,
            Some("revoked"),
        ),
        (
            format!("?mt={}", device_token.expose()),
            401,
            3404,
            Some("device_revoked"),
        ),
        (
            format!("?mt={}", mismatch_token.expose()),
            401,
            3404,
            Some("host_mismatch"),
        ),
        (format!("?mt={}", host_token.expose()), 403, 3403, None),
    ] {
        let request = test::TestRequest::get()
            .uri(&format!("/v1/dist/apps/test/manifest{query}"))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status().as_u16(), status);
        let body: serde_json::Value = test::read_body_json(response).await;
        assert_eq!(body["code"], code);
        assert_eq!(body["details"]["reason"].as_str(), reason);
    }
    for token in [expired, revoked, device_token, mismatch_token, host_token] {
        assert_eq!(last_used(&mut admin, token.hash()), None);
    }
}

/// Prepare a real login that inherits only the distribution application role.
fn fixture(label: &str) -> (PgConnection, PgConnection) {
    let (admin, app_url) = fixture_url(label);
    (admin, PgConnection::establish(app_url.as_str()).unwrap())
}

/// Supply the restricted login URL for contracts requiring multiple SQL connections.
fn fixture_url(label: &str) -> (PgConnection, reqwest::Url) {
    let url = pg_test_db::fresh_database_url(label);
    let mut admin = PgConnection::establish(&url).unwrap();
    let role = format!("manifest_contract_{}", Uuid::new_v4().simple());
    admin
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS; GRANT mp_dist_app TO {role}"
        ))
        .unwrap();
    let mut app_url = reqwest::Url::parse(&url).unwrap();
    app_url.set_username(&role).unwrap();
    app_url.set_password(None).unwrap();
    (admin, app_url)
}

/// Add a host and an active device in a new tenant.
fn seed_device(admin: &mut PgConnection, label: &str) -> Device {
    let device = Device {
        tenant: Uuid::new_v4(),
        host: Uuid::new_v4(),
        id: Uuid::new_v4(),
    };
    let Device { tenant, host, id } = device;
    admin
        .batch_execute(&format!(
            "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','{label}','{label}.example');
             INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
             VALUES ('{host}','{tenant}','{label}','{label}',ARRAY['ios']);
             INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,platform)
             VALUES ('{id}','{tenant}','{host}',decode(repeat('a',64),'hex'),decode(repeat('b',64),'hex'),'ios');"
        ))
        .unwrap();
    device
}

/// Add a second device to an existing host without crossing its tenant boundary.
fn seed_peer(admin: &mut PgConnection, device: &Device) -> Uuid {
    let id = Uuid::new_v4();
    admin.batch_execute(&format!(
        "INSERT INTO mp_auth.device_key (id, tenant_id, host_app_id, device_hash, public_key, platform)
         VALUES ('{id}', '{}', '{}', decode(repeat('c',64),'hex'), decode(repeat('d',64),'hex'), 'ios')",
        device.tenant, device.host
    )).unwrap();
    id
}

#[derive(QueryableByName)]
struct StoredToken {
    #[diesel(sql_type = Binary)]
    token_hash: Vec<u8>,
    #[diesel(sql_type = SqlUuid)]
    tenant_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    host_app_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    device_key_id: Uuid,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Text)]
    serialized: String,
}

#[derive(QueryableByName)]
struct TokenTimes {
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    revoked_at: Option<DateTime<Utc>>,
}

/// Read the exact stored usage timestamp without going through the write guarded by the test.
fn last_used(conn: &mut PgConnection, digest: [u8; 32]) -> Option<DateTime<Utc>> {
    #[derive(QueryableByName)]
    struct Usage {
        #[diesel(sql_type = Nullable<Timestamptz>)]
        last_used_at: Option<DateTime<Utc>>,
    }
    diesel::sql_query("SELECT last_used_at FROM mp_dist.manifest_token WHERE token_hash = $1")
        .bind::<Binary, _>(digest.as_slice())
        .get_result::<Usage>(conn)
        .unwrap()
        .last_used_at
}

/// Separate serving connections share the same one-minute usage floor and respect expiry.
#[test]
fn should_write_manifest_usage_at_most_once_per_minute() {
    let (mut admin, url) = fixture_url("manifest_usage");
    let mut first = PgConnection::establish(url.as_str()).unwrap();
    let mut second = PgConnection::establish(url.as_str()).unwrap();
    let device = seed_device(&mut admin, "usage-token");
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let issued =
        ManifestTokenRepository::issue(&mut first, device.tenant, device.host, device.id, now)
            .unwrap();
    let digest = issued.token.hash();
    ManifestTokenRepository::mark_used(&mut second, Uuid::new_v4(), &digest, now).unwrap();
    assert_eq!(last_used(&mut admin, digest), None);
    ManifestTokenRepository::mark_used(&mut first, device.tenant, &digest, now).unwrap();
    ManifestTokenRepository::mark_used(
        &mut second,
        device.tenant,
        &digest,
        now + Duration::seconds(59),
    )
    .unwrap();
    assert_eq!(last_used(&mut admin, digest), Some(now));
    let second_write = now + Duration::seconds(60);
    ManifestTokenRepository::mark_used(&mut second, device.tenant, &digest, second_write).unwrap();
    ManifestTokenRepository::mark_used(&mut first, device.tenant, &digest, issued.expires_at)
        .unwrap();
    assert_eq!(last_used(&mut admin, digest), Some(second_write));
}

/// Read persisted timestamps independently of the token repository.
fn token_times(conn: &mut PgConnection, digest: [u8; 32]) -> TokenTimes {
    diesel::sql_query(
        "SELECT expires_at, revoked_at FROM mp_dist.manifest_token WHERE token_hash = $1",
    )
    .bind::<Binary, _>(digest.as_slice())
    .get_result(conn)
    .unwrap()
}

/// Rotation preserves a shorter expiry, caps overlap at seven days, and retains issue order.
#[test]
fn should_rotate_with_exact_overlap_and_revoke_the_oldest() {
    let (mut admin, mut app) = fixture("manifest_rotate");
    let device = seed_device(&mut admin, "rotate-token");
    let now = Utc.with_ymd_and_hms(2026, 3, 7, 12, 0, 0).unwrap();
    app.batch_execute("SET TIME ZONE 'America/New_York'")
        .unwrap();
    let first = ManifestTokenRepository::issue(
        &mut app,
        device.tenant,
        device.host,
        device.id,
        now - Duration::days(25),
    )
    .unwrap()
    .token
    .hash();

    let rotate = |conn: &mut PgConnection| {
        ManifestTokenRepository::rotate(conn, device.tenant, device.host, device.id, now).unwrap()
    };
    let rolled_back = TenantTx::run(&mut app, device.tenant, |conn| {
        rotate(conn);
        Err::<(), _>(RepositoryError::Internal("rotation cancelled".into()))
    });
    assert!(matches!(rolled_back, Err(RepositoryError::Internal(_))));
    let second = rotate(&mut app);
    let first_still_valid = token_times(&mut admin, first);
    assert_eq!(first_still_valid.expires_at, now + Duration::days(5));
    assert_eq!(first_still_valid.revoked_at, None);
    assert_eq!(second.expires_at, now + Duration::days(30));

    let third = rotate(&mut app);
    assert_eq!(token_times(&mut admin, first).revoked_at, Some(now));
    let overlap = token_times(&mut admin, second.token.hash());
    assert_eq!(overlap.expires_at, now + Duration::days(7));
    assert_eq!(overlap.revoked_at, None);

    let fourth = rotate(&mut app);
    assert_eq!(
        token_times(&mut admin, second.token.hash()).revoked_at,
        Some(now)
    );
    assert_eq!(token_times(&mut admin, third.token.hash()).revoked_at, None);
    assert_eq!(
        token_times(&mut admin, fourth.token.hash()).revoked_at,
        None
    );
    assert_eq!(
        token_times(&mut admin, fourth.token.hash()).expires_at,
        now + Duration::days(30)
    );
}

/// A second SQL connection cannot rotate while the first holds the device lock.
#[test]
fn should_serialize_rotation_and_keep_the_newest_legacy_token() {
    let (mut admin, url) = fixture_url("manifest_rotation_concurrency");
    let mut first_connection = PgConnection::establish(url.as_str()).unwrap();
    let mut second_connection = PgConnection::establish(url.as_str()).unwrap();
    second_connection
        .batch_execute("SET lock_timeout = '100ms'")
        .unwrap();
    let device = seed_device(&mut admin, "same-time-rotation");
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let mut legacy = Vec::new();
    for days in [2, 1] {
        let issued = ManifestTokenRepository::issue(
            &mut first_connection,
            device.tenant,
            device.host,
            device.id,
            now - Duration::days(days),
        )
        .unwrap();
        legacy.push(issued.token.hash());
    }
    admin
        .batch_execute("UPDATE mp_dist.manifest_token SET issue_order = NULL")
        .unwrap();
    let rotate = |conn: &mut PgConnection| {
        ManifestTokenRepository::rotate(conn, device.tenant, device.host, device.id, now)
    };
    let first = TenantTx::run(&mut first_connection, device.tenant, |conn| {
        let first = rotate(conn)?;
        let blocked = rotate(&mut second_connection).unwrap_err();
        assert!(blocked.to_string().contains("lock timeout"));
        Ok(first)
    })
    .unwrap();
    assert_eq!(token_times(&mut admin, legacy[0]).revoked_at, Some(now));
    assert_eq!(token_times(&mut admin, legacy[1]).revoked_at, None);
    let second = rotate(&mut second_connection).unwrap();
    assert_eq!(token_times(&mut admin, legacy[1]).revoked_at, Some(now));
    assert_eq!(token_times(&mut admin, first.token.hash()).revoked_at, None);
    assert_eq!(
        token_times(&mut admin, second.token.hash()).revoked_at,
        None
    );
}

/// A stopped host is rejected immediately, and durable revocation covers only its credentials.
#[test]
fn should_resolve_expiry_and_cascade_revocation_from_a_suspended_host() {
    let (mut admin, mut app) = fixture("manifest_host_revoke");
    let own = seed_device(&mut admin, "revoke-own");
    let other = seed_device(&mut admin, "revoke-other");
    let peer = seed_peer(&mut admin, &own);
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let issue = |conn: &mut PgConnection, tenant, host, device| {
        ManifestTokenRepository::issue(conn, tenant, host, device, now)
            .unwrap()
            .token
            .hash()
    };
    let own_digest = issue(&mut app, own.tenant, own.host, own.id);
    let peer_digest = issue(&mut app, own.tenant, own.host, peer);
    let other_digest = issue(&mut app, other.tenant, other.host, other.id);
    let lookup = |conn: &mut PgConnection, digest: &[u8; 32], at| {
        ManifestTokenRepository::lookup(conn, digest, at).unwrap()
    };
    let expires_at = now + Duration::days(30);
    assert_eq!(
        lookup(
            &mut app,
            &own_digest,
            expires_at - Duration::microseconds(1)
        ),
        ManifestTokenStatus::Active(ManifestTokenBinding {
            tenant_id: own.tenant,
            host_app_id: own.host,
            device_key_id: own.id,
            expires_at,
        })
    );
    assert_eq!(
        lookup(&mut app, &own_digest, expires_at),
        ManifestTokenStatus::Expired
    );
    assert_eq!(
        lookup(&mut app, &[0; 32], now),
        ManifestTokenStatus::Missing
    );

    TenantTx::run(&mut admin, own.tenant, |conn| {
        conn.batch_execute("SET LOCAL ROLE mp_identity_app")?;
        diesel::sql_query(
            "UPDATE mp_identity.host_app SET state = 'suspended' WHERE tenant_id = $1 AND id = $2",
        )
        .bind::<SqlUuid, _>(own.tenant)
        .bind::<SqlUuid, _>(own.host)
        .execute(conn)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        lookup(&mut app, &own_digest, now),
        ManifestTokenStatus::HostSuspended
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_host(&mut app, other.tenant, own.host, now).unwrap(),
        0
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_host(&mut app, own.tenant, own.host, now).unwrap(),
        2
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_host(
            &mut app,
            own.tenant,
            own.host,
            now + Duration::seconds(1)
        )
        .unwrap(),
        0
    );
    for digest in [own_digest, peer_digest] {
        assert_eq!(lookup(&mut app, &digest, now), ManifestTokenStatus::Revoked);
        assert_eq!(token_times(&mut admin, digest).revoked_at, Some(now));
    }
    assert!(matches!(
        lookup(&mut app, &other_digest, now),
        ManifestTokenStatus::Active(_)
    ));
}

/// Device revocation leaves the host's other devices intact and rejects inconsistent legacy rows.
#[test]
fn should_revoke_only_one_device_and_reject_mismatched_bindings() {
    let (mut admin, mut app) = fixture("manifest_device_revoke");
    let own = seed_device(&mut admin, "device-revoke");
    let other = seed_device(&mut admin, "device-other");
    let peer = seed_peer(&mut admin, &own);
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let issue = |conn: &mut PgConnection, id| {
        ManifestTokenRepository::issue(conn, own.tenant, own.host, id, now)
            .unwrap()
            .token
            .hash()
    };
    let own_digest = issue(&mut app, own.id);
    let peer_digest = issue(&mut app, peer);
    admin
        .batch_execute(&format!(
            "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{}'",
            own.id
        ))
        .unwrap();
    assert_eq!(
        ManifestTokenRepository::lookup(&mut app, &own_digest, now).unwrap(),
        ManifestTokenStatus::DeviceRevoked
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_device(&mut app, own.tenant, other.host, own.id, now)
            .unwrap(),
        0
    );
    assert_eq!(
        ManifestTokenRepository::revoke_for_device(&mut app, own.tenant, own.host, own.id, now)
            .unwrap(),
        1
    );
    assert_eq!(
        ManifestTokenRepository::lookup(&mut app, &own_digest, now).unwrap(),
        ManifestTokenStatus::Revoked
    );
    assert!(matches!(
        ManifestTokenRepository::lookup(&mut app, &peer_digest, now).unwrap(),
        ManifestTokenStatus::Active(_)
    ));

    diesel::sql_query("UPDATE mp_dist.manifest_token SET host_app_id = $1 WHERE token_hash = $2")
        .bind::<SqlUuid, _>(other.host)
        .bind::<Binary, _>(peer_digest.as_slice())
        .execute(&mut admin)
        .unwrap();
    assert_eq!(
        ManifestTokenRepository::lookup(&mut app, &peer_digest, now).unwrap(),
        ManifestTokenStatus::HostMismatch
    );
}

/// Verify exact expiry, digest-only persistence and composition with device registration.
#[test]
fn should_issue_and_persist_only_the_digest_in_the_callers_transaction() {
    let (mut admin, mut app) = fixture("manifest_issue");
    let device = seed_device(&mut admin, "issue-token");
    let now = Utc.with_ymd_and_hms(2026, 3, 7, 12, 0, 0).unwrap();
    app.batch_execute("SET TIME ZONE 'America/New_York'")
        .unwrap();

    let rolled_back = TenantTx::run(&mut app, device.tenant, |conn| {
        ManifestTokenRepository::issue(conn, device.tenant, device.host, device.id, now)?;
        Err::<(), _>(RepositoryError::Internal(
            "device registration rejected".into(),
        ))
    });
    assert!(matches!(rolled_back, Err(RepositoryError::Internal(_))));
    let issued =
        ManifestTokenRepository::issue(&mut app, device.tenant, device.host, device.id, now)
            .unwrap();
    assert!(issued.token.expose().starts_with("mpmt_"));
    assert_eq!(issued.expires_at, now + Duration::days(30));

    let rows = diesel::sql_query(
        "SELECT m.*, to_jsonb(m)::text AS serialized FROM mp_dist.manifest_token AS m",
    )
    .load::<StoredToken>(&mut admin)
    .unwrap();
    let [stored] = rows.as_slice() else {
        panic!("only the committed token should exist")
    };
    assert!(stored.token_hash == issued.token.hash());
    assert_eq!(stored.tenant_id, device.tenant);
    assert_eq!(stored.host_app_id, device.host);
    assert_eq!(stored.device_key_id, device.id);
    assert_eq!(stored.created_at, now);
    assert_eq!(stored.expires_at, issued.expires_at);
    assert!(!stored.serialized.contains(issued.token.expose()));
}

/// A caller may only issue for an active device on an active host in the pinned tenant.
#[test]
fn should_reject_mismatched_or_inactive_bindings() {
    let (mut admin, mut app) = fixture("manifest_scope");
    let own = seed_device(&mut admin, "scope-own");
    let other = seed_device(&mut admin, "scope-other");
    let sibling_host = Uuid::new_v4();
    admin
        .batch_execute(&format!(
            "INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms)
             VALUES ('{sibling_host}','{}','sibling','sibling',ARRAY['ios']);",
            own.tenant
        ))
        .unwrap();
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();

    for (tenant, host, device) in [
        (own.tenant, sibling_host, own.id),
        (own.tenant, own.host, other.id),
        (own.tenant, other.host, other.id),
        (other.tenant, own.host, own.id),
        (own.tenant, own.host, Uuid::new_v4()),
    ] {
        assert!(matches!(
            ManifestTokenRepository::issue(&mut app, tenant, host, device, now),
            Err(RepositoryError::NotFound(_))
        ));
    }
    for (sql, device) in [
        (
            format!(
                "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{}'",
                own.id
            ),
            own,
        ),
        (
            format!(
                "UPDATE mp_identity.host_app SET state='suspended' WHERE id='{}'",
                other.host
            ),
            other,
        ),
    ] {
        admin.batch_execute(&sql).unwrap();
        assert!(matches!(
            ManifestTokenRepository::issue(&mut app, device.tenant, device.host, device.id, now),
            Err(RepositoryError::NotFound(_))
        ));
    }

    let rows = diesel::sql_query(
        "SELECT m.*, to_jsonb(m)::text AS serialized FROM mp_dist.manifest_token AS m",
    )
    .load::<StoredToken>(&mut admin)
    .unwrap();
    assert!(rows.is_empty());
}

/// Row locks keep revocation and key replacement from passing an in-flight issuance.
#[test]
fn should_hold_host_and_device_locks_until_the_outer_commit() {
    let (mut admin, mut app) = fixture("manifest_lock");
    let device = seed_device(&mut admin, "lock-token");
    let now = Utc.with_ymd_and_hms(2026, 11, 25, 12, 0, 0).unwrap();
    let suspend = format!(
        "UPDATE mp_identity.host_app SET state='suspended' WHERE id='{}'",
        device.host
    );
    let revoke = format!(
        "UPDATE mp_auth.device_key SET state='revoked' WHERE id='{}'",
        device.id
    );
    admin.batch_execute("SET lock_timeout = '100ms'").unwrap();

    TenantTx::run(&mut app, device.tenant, |conn| {
        ManifestTokenRepository::issue(conn, device.tenant, device.host, device.id, now)?;
        for sql in [&suspend, &revoke] {
            let error = admin.batch_execute(sql).unwrap_err();
            assert!(error.to_string().contains("lock timeout"), "{error}");
        }
        Ok(())
    })
    .unwrap();
    admin.batch_execute(&suspend).unwrap();
    admin.batch_execute(&revoke).unwrap();

    // Direct SQL with the runtime login must still present an explicit tenant scope.
    let result = diesel::sql_query(
        "SELECT mp_dist.issue_manifest_token($1, $2, $3, decode(repeat('c',64),'hex'), $4)",
    )
    .bind::<SqlUuid, _>(device.tenant)
    .bind::<SqlUuid, _>(device.host)
    .bind::<SqlUuid, _>(device.id)
    .bind::<Timestamptz, _>(now)
    .execute(&mut app);
    let error = result.unwrap_err();
    assert!(error.to_string().contains("requires the current tenant"));
}
