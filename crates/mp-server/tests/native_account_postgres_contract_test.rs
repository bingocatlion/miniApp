//! Native account registration and login through the production OAuth scope.
#![cfg(feature = "miniapp-sdk-oauth")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

use actix_web::{test, web, App};
use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use chrono::{DateTime, Duration, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::{Text, Uuid as SqlUuid},
    Connection, OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::{OpaqueToken, PublicIdKind};
use mp_server::{
    repository::diesel_impl::{
        device_key::DeviceScope,
        device_session::{DeviceSessionProof, DeviceSessionRepository},
        native_otp::{NativeOtpContext, NativeOtpIssuance, NativeOtpPurpose, NativeOtpRepository},
    },
    roles::Surface,
    security::kms::LocalKmsEnvelope,
    services::tenant_key::TenantKeyService,
    surfaces::{self, device_session::DeviceSessionVerifier},
    worker::Clock,
};
use serde_json::{json, Value};
use uuid::Uuid;

#[cfg(feature = "redis-cache")]
use mp_infra::cache::{CacheClient, CacheKeyspace};

struct LoginClock(Mutex<DateTime<Utc>>);

impl Clock for LoginClock {
    /// Returns the configured Auth instant for expiry and throttling.
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}

struct NativeFixture {
    database_url: String,
    owner: PgConnection,
    tenant: Uuid,
    device: Uuid,
    sibling: Uuid,
    receipt: OpaqueToken,
    sibling_receipt: OpaqueToken,
    mapped_receipt: OpaqueToken,
    pool: Pool<ConnectionManager<PgConnection>>,
    clock: Arc<LoginClock>,
    keys: web::Data<TenantKeyService>,
    kms: Arc<LocalKmsEnvelope>,
    #[cfg(feature = "redis-cache")]
    cache: Option<CacheClient>,
}

/// Sets up a scoped Auth login role, two anonymous native devices and a mapped host.
fn fixture(label: &str) -> NativeFixture {
    let url = pg_test_db::fresh_database_url(label);
    let mut owner = PgConnection::establish(&url).unwrap();
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let mapped = Uuid::now_v7();
    let device = Uuid::now_v7();
    let sibling = Uuid::now_v7();
    let mapped_device = Uuid::now_v7();
    let login = format!("native_login_{}", Uuid::new_v4().simple());
    let now = DateTime::from_timestamp_micros(Utc::now().timestamp_micros()).unwrap();
    owner.batch_execute(&format!(
        "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_auth_app TO {login};
         INSERT INTO public.tenants (id,name,domain) VALUES ('{tenant}','Native','native-login.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms,user_source) VALUES
           ('{host}','{tenant}','native-login-host','Native',ARRAY['ios'],'native'),
           ('{mapped}','{tenant}','mapped-login-host','Mapped',ARRAY['ios'],'host');
         INSERT INTO mp_auth.device_key (id,tenant_id,host_app_id,device_hash,public_key) VALUES
           ('{device}','{tenant}','{host}',decode(repeat('01',32),'hex'),decode(repeat('02',32),'hex')),
           ('{sibling}','{tenant}','{host}',decode(repeat('03',32),'hex'),decode(repeat('02',32),'hex')),
           ('{mapped_device}','{tenant}','{mapped}',decode(repeat('04',32),'hex'),decode(repeat('02',32),'hex'));"
    )).unwrap();
    let mut issue = |host_app_id, device_key_id| {
        DeviceSessionRepository::issue(
            &mut owner,
            DeviceScope {
                tenant_id: tenant,
                host_app_id,
            },
            DeviceSessionProof {
                device_key_id,
                public_key: &[2; 32],
                host_session_id: None,
                host_key_environment: "production",
            },
            now,
        )
        .unwrap()
        .token
    };
    let receipt = issue(host, device);
    let sibling_receipt = issue(host, sibling);
    let mapped_receipt = issue(mapped, mapped_device);
    let mut auth_url = url::Url::parse(&url).unwrap();
    auth_url.set_username(&login).unwrap();
    auth_url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(4)
        .build(ConnectionManager::new(auth_url.to_string()))
        .unwrap();
    let clock = Arc::new(LoginClock(Mutex::new(now)));
    let temporary = tempfile::tempdir().unwrap();
    let key_path = temporary.path().join("kms.key");
    std::fs::write(&key_path, [12; 32]).unwrap();
    let kms = Arc::new(LocalKmsEnvelope::from_file("development", &key_path).unwrap());
    let keys = web::Data::new(TenantKeyService::new(
        pool.clone(),
        kms.clone(),
        "local-native-login",
    ));
    NativeFixture {
        database_url: url,
        owner,
        tenant,
        device,
        sibling,
        receipt,
        sibling_receipt,
        mapped_receipt,
        pool,
        clock,
        keys,
        kms,
        #[cfg(feature = "redis-cache")]
        cache: None,
    }
}

/// Starts the same OAuth scope and credential verifier used by the serving process.
async fn oauth_app(
    fixture: &NativeFixture,
) -> impl actix_web::dev::Service<
    actix_http::Request,
    Response = actix_web::dev::ServiceResponse,
    Error = actix_web::Error,
> {
    let verifier = DeviceSessionVerifier::new(fixture.pool.clone(), fixture.clock.clone());
    #[cfg(feature = "redis-cache")]
    let verifier = match &fixture.cache {
        Some(cache) => verifier.with_redis(
            cache.clone(),
            Arc::new(mp_server::monitoring::SystemMetrics::default()),
        ),
        None => verifier,
    };
    test::init_service(
        App::new()
            .app_data(web::Data::new(verifier))
            .app_data(fixture.keys.clone())
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &BTreeSet::from([Surface::OAuth]),
                    &surfaces::SurfaceChains::offline(),
                    surfaces::mount_all,
                )
            }),
    )
    .await
}

/// Uses the exact anonymous receipt and verifies password failures, OTP recovery and timed lockout.
#[actix_web::test]
async fn should_log_in_native_accounts_and_enforce_shared_attempt_limits() {
    let mut fixture = fixture("native_login");
    let app = oauth_app(&fixture).await;
    let NativeFixture {
        ref mut owner,
        tenant,
        device,
        ref receipt,
        ref sibling_receipt,
        ref mapped_receipt,
        ref pool,
        ref clock,
        ref keys,
        ..
    } = fixture;
    let now = clock.now();
    let user = Uuid::now_v7();
    let contact = "member@example.org";
    let password = "local-contract-password";
    let hash = Argon2::default()
        .hash_password(
            password.as_bytes(),
            &SaltString::encode_b64(b"local-native-test").unwrap(),
        )
        .unwrap()
        .to_string();
    diesel::sql_query(
        "INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source,login_id,login_id_kind,password_hash)
          VALUES ($1,$2,$3,'native',$4,'email',$5)",
    )
    .bind::<SqlUuid, _>(user)
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(PublicIdKind::EndUser.encode(user.as_u128()))
    .bind::<Text, _>(contact)
    .bind::<Text, _>(hash)
    .execute(owner)
    .unwrap();
    let request = |token: &str, payload: Value| {
        test::TestRequest::post()
            .uri("/oauth2/native:login")
            .insert_header(("Authorization", format!("Device {token}")))
            .set_json(payload)
            .to_request()
    };
    let send = |token, payload| test::call_service(&app, request(token, payload));
    let wrong_password = json!({"login_id": contact, "password": "incorrect"});
    let wrong_otp = json!({"login_id": contact, "otp": "765432"});
    let valid_password = json!({"login_id": "MEMBER@EXAMPLE.ORG", "password": password});
    let denied = send(mapped_receipt.expose(), valid_password.clone()).await;
    assert_eq!(test::read_body_json::<Value, _>(denied).await["code"], 1103);
    let malformed = send(
        receipt.expose(),
        json!({"login_id": contact, "password": password, "otp": "123456"}),
    )
    .await;
    assert_eq!(
        test::read_body_json::<Value, _>(malformed).await["code"],
        1001
    );
    for attempt in 1..=5 {
        let current = if attempt % 2 == 0 {
            sibling_receipt.expose()
        } else {
            receipt.expose()
        };
        let failed = send(current, wrong_password.clone()).await;
        let code = if attempt == 5 { 1104 } else { 1100 };
        assert_eq!(test::read_body_json::<Value, _>(failed).await["code"], code);
    }
    let require_otp = send(receipt.expose(), valid_password.clone()).await;
    assert_eq!(
        test::read_body_json::<Value, _>(require_otp).await["code"],
        1104
    );
    for attempt in 6..=10 {
        let failed = send(receipt.expose(), wrong_otp.clone()).await;
        let code = if attempt == 10 { 1005 } else { 1100 };
        assert_eq!(test::read_body_json::<Value, _>(failed).await["code"], code);
    }
    let locked = send(sibling_receipt.expose(), valid_password.clone()).await;
    assert_eq!(locked.status().as_u16(), 429);
    assert_eq!(locked.headers().get("Retry-After").unwrap(), "900");
    assert_eq!(
        test::read_body_json::<Value, _>(locked).await["details"]["retry_after"],
        900
    );
    let resume = now + Duration::minutes(15);
    *clock.0.lock().unwrap() = resume;
    for attempt in 1..=5 {
        let failed = send(receipt.expose(), wrong_password.clone()).await;
        assert_eq!(
            test::read_body_json::<Value, _>(failed).await["code"],
            if attempt == 5 { 1104 } else { 1100 }
        );
    }
    let key = keys.get_or_init(tenant).await.unwrap();
    let NativeOtpIssuance::Issued { code, .. } = NativeOtpRepository::issue(
        &mut pool.get().unwrap(),
        NativeOtpContext {
            tenant_id: tenant,
            device_key_id: device,
            login_id: contact,
            purpose: NativeOtpPurpose::Login,
        },
        key.expose(),
        resume,
    )
    .unwrap() else {
        panic!("expected a new OTP");
    };
    let otp = json!({"login_id": contact, "otp": code.as_str()});
    let wrong_device = send(sibling_receipt.expose(), otp.clone()).await;
    assert_eq!(
        test::read_body_json::<Value, _>(wrong_device).await["code"],
        1100
    );
    let logged_in = send(receipt.expose(), otp).await;
    assert_eq!(logged_in.status().as_u16(), 200);
    assert_eq!(
        logged_in.headers().get("Cache-Control").unwrap(),
        "no-store"
    );
    let body: Value = test::read_body_json(logged_in).await;
    assert_eq!(
        body["data"]["user_ref"],
        PublicIdKind::EndUser.encode(user.as_u128())
    );
    assert_eq!(body["data"]["expires_in"], 86400);
    let bound = body["data"]["device_session"].as_str().unwrap();
    let fresh = DeviceSessionRepository::lookup(owner, bound, resume)
        .unwrap()
        .unwrap();
    assert_eq!((fresh.device_key_id, fresh.user_id), (device, Some(user)));
    assert!(
        DeviceSessionRepository::lookup(owner, receipt.expose(), resume)
            .unwrap()
            .is_none()
    );
    let stale = send(receipt.expose(), valid_password.clone()).await;
    assert_eq!(test::read_body_json::<Value, _>(stale).await["code"], 3414);
    let already_bound = send(bound, valid_password.clone()).await;
    assert_eq!(
        test::read_body_json::<Value, _>(already_bound).await["code"],
        1103
    );
    let password_login = send(sibling_receipt.expose(), valid_password).await;
    assert_eq!(password_login.status().as_u16(), 200);
}

#[derive(QueryableByName)]
struct RegisteredAccount {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Text)]
    user_ref: String,
    #[diesel(sql_type = Text)]
    password_hash: String,
}

#[derive(QueryableByName)]
struct QueuedOtp {
    #[diesel(sql_type = SqlUuid)]
    challenge_id: Uuid,
    #[diesel(sql_type = Text)]
    channel: String,
    #[diesel(sql_type = diesel::sql_types::Binary)]
    envelope: Vec<u8>,
}

/// Checks durable issuance, quota sharing and protected notification payloads for both channels.
#[actix_web::test]
async fn should_queue_native_codes_atomically_without_exposing_them() {
    use aes_gcm::{
        aead::{Aead, KeyInit, Payload},
        Aes256Gcm, Nonce,
    };
    use hmac::{Hmac, Mac};
    use sha2::Sha256;

    let mut fixture = fixture("native_otp_issue");
    let app = oauth_app(&fixture).await;
    let send = |receipt: &str, contact: &str, purpose: &str| {
        test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/oauth2/native:otp")
                .insert_header(("Authorization", format!("Device {receipt}")))
                .set_json(json!({"login_id": contact, "purpose": purpose}))
                .to_request(),
        )
    };
    let contact = "notify-member@example.org";
    let denied = send(fixture.mapped_receipt.expose(), contact, "register").await;
    assert_eq!(test::read_body_json::<Value, _>(denied).await["code"], 1103);
    let invalid = send(fixture.receipt.expose(), contact, "unknown").await;
    assert_eq!(
        test::read_body_json::<Value, _>(invalid).await["code"],
        1001
    );

    fixture.owner.batch_execute(
        "ALTER TABLE mp_notify.native_otp_delivery ADD CONSTRAINT fixture_queue_failure CHECK (false) NOT VALID",
    ).unwrap();
    let failed = send(fixture.receipt.expose(), contact, "register").await;
    assert_eq!(test::read_body_json::<Value, _>(failed).await["code"], 1003);
    fixture
        .owner
        .batch_execute(
            "ALTER TABLE mp_notify.native_otp_delivery DROP CONSTRAINT fixture_queue_failure",
        )
        .unwrap();

    let accepted = send(
        fixture.receipt.expose(),
        "  NOTIFY-MEMBER@EXAMPLE.ORG  ",
        "register",
    )
    .await;
    assert_eq!(accepted.status().as_u16(), 200);
    assert_eq!(accepted.headers().get("Cache-Control").unwrap(), "no-store");
    assert_eq!(
        test::read_body_json::<Value, _>(accepted).await["data"],
        json!({"expires_in": 600})
    );
    let limited = send(fixture.sibling_receipt.expose(), contact, "login").await;
    assert_eq!(limited.status().as_u16(), 429);
    assert_eq!(limited.headers().get("Retry-After").unwrap(), "60");
    assert_eq!(
        test::read_body_json::<Value, _>(limited).await["code"],
        1005
    );
    let phone = "+12025550124";
    let sms = send(fixture.sibling_receipt.expose(), phone, "login").await;
    assert_eq!(sms.status().as_u16(), 200);

    let deliveries = diesel::sql_query(
        "SELECT challenge_id, channel, envelope FROM mp_notify.native_otp_delivery
         WHERE tenant_id = $1 ORDER BY channel",
    )
    .bind::<SqlUuid, _>(fixture.tenant)
    .load::<QueuedOtp>(&mut fixture.owner)
    .unwrap();
    assert_eq!(deliveries.len(), 2);
    assert!(diesel::sql_query(
        "SELECT challenge_id, channel, envelope FROM mp_notify.native_otp_delivery"
    )
    .load::<QueuedOtp>(&mut fixture.pool.get().unwrap())
    .is_err_and(
        |error| matches!(error, diesel::result::Error::DatabaseError(_, info)
            if info.message().contains("permission denied"))
    ));
    let tenant_key = fixture.keys.get_or_init(fixture.tenant).await.unwrap();
    let key: &[u8; 32] = tenant_key.expose();
    let mut derived = <Hmac<Sha256> as Mac>::new_from_slice(key).unwrap();
    derived.update(b"mp-native-otp:delivery-key:v1\0");
    let cipher = Aes256Gcm::new_from_slice(&derived.finalize().into_bytes()).unwrap();
    let expires_at = fixture.clock.now() + Duration::minutes(10);
    for (row, channel, channel_id, destination, device_key_id, purpose) in [
        (
            &deliveries[0],
            "email",
            1,
            contact,
            fixture.device,
            NativeOtpPurpose::Register,
        ),
        (
            &deliveries[1],
            "sms",
            2,
            phone,
            fixture.sibling,
            NativeOtpPurpose::Login,
        ),
    ] {
        assert_eq!(row.channel, channel);
        assert_eq!(row.envelope[0], 1);
        let mut aad = fixture.tenant.as_bytes().to_vec();
        aad.extend_from_slice(row.challenge_id.as_bytes());
        aad.push(channel_id);
        aad.extend_from_slice(&expires_at.timestamp_micros().to_be_bytes());
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&row.envelope[1..13]),
                Payload {
                    msg: &row.envelope[13..],
                    aad: &aad,
                },
            )
            .unwrap();
        let (code, actual_destination) = plaintext.split_at(6);
        assert_eq!(actual_destination, destination.as_bytes());
        let code = std::str::from_utf8(code).unwrap();
        assert!(NativeOtpRepository::consume(
            &mut fixture.pool.get().unwrap(),
            NativeOtpContext {
                tenant_id: fixture.tenant,
                device_key_id,
                login_id: destination,
                purpose
            },
            key,
            code,
            fixture.clock.now(),
        )
        .unwrap());
    }
}

/// Dispatches both channels to a loopback provider and carries the same retry identity.
#[actix_web::test]
async fn should_send_native_otp_with_fenced_retries_and_expiry() {
    use actix_web::{HttpRequest, HttpResponse, HttpServer};
    use mp_server::outbox::native_otp::{NativeOtpSender, NativeOtpTransport};
    use mp_server::worker::{lease, Worker, WorkerCtx};
    use std::{net::TcpListener, time::Duration as StdDuration};
    use tokio_util::sync::CancellationToken;

    let mut fixture = fixture("native_otp_sender");
    let app = oauth_app(&fixture).await;
    let queue = |contact: &str| {
        test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/oauth2/native:otp")
                .insert_header((
                    "Authorization",
                    format!("Device {}", fixture.receipt.expose()),
                ))
                .set_json(json!({"login_id": contact, "purpose": "register"}))
                .to_request(),
        )
    };
    assert_eq!(queue("expired@example.org").await.status().as_u16(), 200);
    let now = fixture.clock.now() + Duration::minutes(10);
    *fixture.clock.0.lock().unwrap() = now;
    assert_eq!(queue("worker@example.org").await.status().as_u16(), 200);
    assert_eq!(queue("+12025550124").await.status().as_u16(), 200);
    let observed = web::Data::new(Mutex::new(Vec::<(String, String, Value)>::new()));
    let sink = observed.clone();
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", socket.local_addr().unwrap());
    let server = HttpServer::new(move || {
        App::new()
            .app_data(sink.clone())
            .default_service(web::post().to(
                |request: HttpRequest,
                 body: web::Json<Value>,
                 sink: web::Data<Mutex<Vec<(String, String, Value)>>>| async move {
                    assert_eq!(
                        request.headers().get("Authorization").unwrap(),
                        "Bearer local-notification-fixture"
                    );
                    let path = request.path().to_owned();
                    let id = request
                        .headers()
                        .get("Idempotency-Key")
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .to_owned();
                    let mut seen = sink.lock().unwrap();
                    let retry = path == "/email" && !seen.iter().any(|(old, _, _)| old == "/email");
                    seen.push((path, id, body.into_inner()));
                    if retry {
                        HttpResponse::ServiceUnavailable().finish()
                    } else {
                        HttpResponse::Accepted().finish()
                    }
                },
            ))
    })
    .workers(1)
    .listen(socket)
    .unwrap()
    .run();
    let server_handle = server.handle();
    actix_web::rt::spawn(server);
    let worker_role = format!("otp_notify_{}", Uuid::new_v4().simple());
    fixture
        .owner
        .batch_execute(&format!(
            "CREATE ROLE {worker_role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_platform_app TO {worker_role};
         GRANT mp_notify_worker TO {worker_role} WITH INHERIT FALSE, SET TRUE;"
        ))
        .unwrap();
    let mut url = url::Url::parse(&fixture.database_url).unwrap();
    url.set_username(&worker_role).unwrap();
    url.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::new(url.to_string()))
        .unwrap();
    let build_sender = || {
        let transport = NativeOtpTransport::new(
            &format!("{origin}/email"),
            &format!("{origin}/sms"),
            "local-notification-fixture",
            true,
        )
        .unwrap();
        let keys = Arc::new(TenantKeyService::new(
            pool.clone(),
            fixture.kms.clone(),
            "local-native-login",
        ));
        NativeOtpSender::new(keys, fixture.clock.clone(), transport)
    };
    let sender = build_sender();
    let holder = "otp-notification-fixture";
    let fencing = lease::acquire(
        &mut pool.get().unwrap(),
        sender.name(),
        holder,
        StdDuration::from_secs(30),
    )
    .unwrap()
    .unwrap();
    let ctx = WorkerCtx {
        pool: pool.clone(),
        name: sender.name(),
        domain: sender.domain(),
        holder: holder.into(),
        fencing,
        cancel: CancellationToken::new(),
    };
    let stale = WorkerCtx {
        fencing: fencing + 1,
        cancel: CancellationToken::new(),
        ..ctx.clone()
    };
    assert!(sender.tick(&stale).await.is_err());
    assert!(observed.lock().unwrap().is_empty());
    assert!(NativeOtpTransport::new(
        &format!("{origin}/email"),
        &format!("{origin}/sms"),
        "local-notification-fixture",
        false,
    )
    .is_err());
    sender.tick(&ctx).await.unwrap();
    assert_eq!(observed.lock().unwrap().len(), 2);
    assert_eq!(sender.tick(&ctx).await.unwrap(), 0);
    *fixture.clock.0.lock().unwrap() = now + Duration::seconds(15);
    let sender = build_sender();
    sender.tick(&ctx).await.unwrap();
    assert_eq!(sender.tick(&ctx).await.unwrap(), 0);
    server_handle.stop(false).await;

    let received = observed.lock().unwrap();
    assert_eq!(received.len(), 3);
    let email = received
        .iter()
        .filter(|(path, _, _)| path == "/email")
        .collect::<Vec<_>>();
    assert_eq!(email.len(), 2);
    assert_eq!(email[0], email[1]);
    assert_eq!(email[0].2["destination"], "worker@example.org");
    let sms = received.iter().find(|(path, _, _)| path == "/sms").unwrap();
    assert_eq!(sms.2["destination"], "+12025550124");
    for job in [email[0], sms] {
        assert!(Uuid::parse_str(&job.1).is_ok());
        let code = job.2["code"].as_str().unwrap();
        assert!(code.len() == 6 && code.bytes().all(|byte| byte.is_ascii_digit()));
    }
}

/// Rolls back account creation and OTP consumption together if device credential issuance fails.
#[actix_web::test]
async fn should_register_and_bind_atomically_with_a_registration_code() {
    let mut fixture = fixture("native_register");
    #[cfg(feature = "redis-cache")]
    let (mut redis, another_receipt) = {
        let redis_url = std::env::var("MP_TEST_REDIS_URL").expect("isolated Redis fixture");
        let namespace = format!("mp:native-register:{}:", Uuid::new_v4());
        let cache = CacheClient::open(
            &redis_url,
            CacheKeyspace::new("test", Some(&namespace)).unwrap(),
        )
        .unwrap();
        let redis = cache.connect().await.unwrap();
        fixture.cache = Some(cache);

        let now = fixture.clock.now();
        let binding =
            DeviceSessionRepository::lookup(&mut fixture.owner, fixture.receipt.expose(), now)
                .unwrap()
                .unwrap();
        let another = DeviceSessionRepository::issue(
            &mut fixture.owner,
            DeviceScope {
                tenant_id: binding.tenant_id,
                host_app_id: binding.host_app_id,
            },
            DeviceSessionProof {
                device_key_id: binding.device_key_id,
                public_key: &[2; 32],
                host_session_id: None,
                host_key_environment: "production",
            },
            now,
        )
        .unwrap();
        (redis, another.token)
    };
    let app = oauth_app(&fixture).await;
    #[cfg(feature = "redis-cache")]
    let read_session = |token: &str| {
        test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/oauth2/session")
                .insert_header(("Authorization", format!("Device {token}")))
                .to_request(),
        )
    };
    #[cfg(feature = "redis-cache")]
    let session_hints = {
        let tokens = [&fixture.receipt, &another_receipt, &fixture.sibling_receipt];
        let hints = tokens.map(|token| format!("mp:dv:{}", hex::encode(token.hash())));
        for (token, address) in tokens.into_iter().zip(&hints) {
            assert_eq!(read_session(token.expose()).await.status().as_u16(), 200);
            assert!(redis
                .get::<Option<String>>(address)
                .await
                .unwrap()
                .is_some());
        }
        hints
    };
    let contact = "new-member@example.org";
    let password = "local-native-register-fixture";
    let key = fixture.keys.get_or_init(fixture.tenant).await.unwrap();
    let issue_code = |device_key_id, purpose, now| {
        let NativeOtpIssuance::Issued { code, .. } = NativeOtpRepository::issue(
            &mut fixture.pool.get().unwrap(),
            NativeOtpContext {
                tenant_id: fixture.tenant,
                device_key_id,
                login_id: contact,
                purpose,
            },
            key.expose(),
            now,
        )
        .unwrap() else {
            panic!("expected a fresh code");
        };
        code
    };
    let payload = |value: &str, kind: &str| {
        json!({
            "login_id": "NEW-MEMBER@EXAMPLE.ORG", "login_id_kind": kind,
            "password": password, "otp": value,
        })
    };
    let send = |receipt: &str, body: Value| {
        test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/oauth2/native:register")
                .insert_header(("Authorization", format!("Device {receipt}")))
                .set_json(body)
                .to_request(),
        )
    };
    let inspect = |owner: &mut PgConnection| {
        diesel::sql_query(
            "SELECT id, user_ref, password_hash FROM mp_auth.mp_user
             WHERE tenant_id = $1 AND source = 'native' AND login_id = $2",
        )
        .bind::<SqlUuid, _>(fixture.tenant)
        .bind::<Text, _>(contact)
        .get_result::<RegisteredAccount>(owner)
        .optional()
        .unwrap()
    };
    let now = fixture.clock.now();
    let login_code = issue_code(fixture.device, NativeOtpPurpose::Login, now);
    let denied = send(fixture.receipt.expose(), payload(&login_code, "email")).await;
    assert_eq!(test::read_body_json::<Value, _>(denied).await["code"], 1100);
    let now = now + Duration::minutes(1);
    *fixture.clock.0.lock().unwrap() = now;
    let code = issue_code(fixture.device, NativeOtpPurpose::Register, now);
    let wrong_kind = send(fixture.receipt.expose(), payload(&code, "phone")).await;
    assert_eq!(
        test::read_body_json::<Value, _>(wrong_kind).await["code"],
        1001
    );
    let mut short_password = payload(&code, "email");
    short_password["password"] = json!("short");
    let rejected = send(fixture.receipt.expose(), short_password).await;
    assert_eq!(
        test::read_body_json::<Value, _>(rejected).await["code"],
        1001
    );
    let wrong_device = send(fixture.sibling_receipt.expose(), payload(&code, "email")).await;
    assert_eq!(
        test::read_body_json::<Value, _>(wrong_device).await["code"],
        1100
    );
    assert!(inspect(&mut fixture.owner).is_none());

    fixture.owner.batch_execute(
        "CREATE FUNCTION public.fixture_deny_bound_session() RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN RAISE EXCEPTION 'fixture bound session unavailable'; END; $$;
         CREATE TRIGGER fixture_deny_bound_session BEFORE INSERT ON mp_auth.device_session
           FOR EACH ROW WHEN (NEW.user_id IS NOT NULL) EXECUTE FUNCTION public.fixture_deny_bound_session();",
    ).unwrap();
    let failed = send(fixture.receipt.expose(), payload(&code, "email")).await;
    assert_eq!(test::read_body_json::<Value, _>(failed).await["code"], 1003);
    #[cfg(feature = "redis-cache")]
    for address in &session_hints {
        assert!(
            redis
                .get::<Option<String>>(address)
                .await
                .unwrap()
                .is_some(),
            "account binding rollback must keep the active session hints"
        );
    }
    assert!(inspect(&mut fixture.owner).is_none());
    assert_eq!(
        DeviceSessionRepository::lookup(&mut fixture.owner, fixture.receipt.expose(), now)
            .unwrap()
            .unwrap()
            .user_id,
        None
    );
    fixture
        .owner
        .batch_execute("DROP TRIGGER fixture_deny_bound_session ON mp_auth.device_session")
        .unwrap();
    let registered = send(fixture.receipt.expose(), payload(&code, "email")).await;
    assert_eq!(registered.status().as_u16(), 200);
    #[cfg(feature = "redis-cache")]
    {
        for address in &session_hints[..2] {
            assert!(
                redis
                    .get::<Option<String>>(address)
                    .await
                    .unwrap()
                    .is_none(),
                "registration must evict every replaced anonymous session hint"
            );
        }
        assert!(redis
            .get::<Option<String>>(&session_hints[2])
            .await
            .unwrap()
            .is_some());
        let stale = read_session(another_receipt.expose()).await;
        assert_eq!(stale.status().as_u16(), 401);
        assert_eq!(test::read_body_json::<Value, _>(stale).await["code"], 3414);
    }
    assert_eq!(
        registered.headers().get("Cache-Control").unwrap(),
        "no-store"
    );
    let body: Value = test::read_body_json(registered).await;
    let account = inspect(&mut fixture.owner).unwrap();
    assert_eq!(body["data"]["user_ref"], account.user_ref);
    assert_eq!(body["data"]["expires_in"], 86400);
    let hash = PasswordHash::new(&account.password_hash).unwrap();
    assert_eq!(hash.algorithm.as_str(), "argon2id");
    Argon2::default()
        .verify_password(password.as_bytes(), &hash)
        .unwrap();
    let device_session = body["data"]["device_session"].as_str().unwrap();
    let bound = DeviceSessionRepository::lookup(&mut fixture.owner, device_session, now)
        .unwrap()
        .unwrap();
    assert_eq!(
        (bound.device_key_id, bound.user_id),
        (fixture.device, Some(account.id))
    );
    assert!(
        DeviceSessionRepository::lookup(&mut fixture.owner, fixture.receipt.expose(), now)
            .unwrap()
            .is_none()
    );

    let later = now + Duration::minutes(1);
    *fixture.clock.0.lock().unwrap() = later;
    let duplicate_code = issue_code(fixture.sibling, NativeOtpPurpose::Register, later);
    let duplicate = send(
        fixture.sibling_receipt.expose(),
        payload(&duplicate_code, "email"),
    )
    .await;
    assert_eq!(
        test::read_body_json::<Value, _>(duplicate).await["code"],
        1201
    );
    assert_eq!(inspect(&mut fixture.owner).unwrap().id, account.id);
    let logged_in = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/oauth2/native:login")
            .insert_header((
                "Authorization",
                format!("Device {}", fixture.sibling_receipt.expose()),
            ))
            .set_json(json!({"login_id": contact, "password": password}))
            .to_request(),
    )
    .await;
    assert_eq!(
        test::read_body_json::<Value, _>(logged_in).await["data"]["user_ref"],
        account.user_ref
    );
    #[cfg(feature = "redis-cache")]
    assert!(
        redis
            .get::<Option<String>>(&session_hints[2])
            .await
            .unwrap()
            .is_none(),
        "native login must evict its replaced anonymous session hint"
    );
}
