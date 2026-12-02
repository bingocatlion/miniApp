//! Native account, distribution, OAuth, and independent Wire2 delivery contract.

use super::{
    absolute_fixture_path, drive_host, FixtureSigner, NativeAccountStack, CONTACT, PASSWORD,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use diesel::{
    connection::SimpleConnection,
    sql_types::{BigInt, Jsonb, Text, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use ed25519_dalek::SigningKey;
use im_protocol::{server::ServerKeyManager, wire2::keys::x25519_public};
use mp_sdk_core::{
    app_session::BindOptions,
    developer_auth::{ConsentDecision, ConsentPrompt, ConsentUi, Prompt},
    im::session::{AppImMessage, AppImMessageEvent, AppImMessages, AppImSession, AppOutboxStatus},
    native_account::{NativeLoginIdKind, NativeLoginProof, NativeOtpPurpose},
    readiness::AccountState,
    HostIdentity, MpConfig, MpSdk, MpSdkBuilder, SdkResult,
};
use mp_server::security::kms::{KmsEnvelope, LocalKmsEnvelope};
use serde_json::json;
use std::{fs, net::TcpListener, path::Path, sync::Arc, time::Duration};
use tokio::process::{Child, Command};
use uuid::Uuid;

const IM_APP_ID: i64 = 714;
const JWT_WRAP_REF: &str = "local:native-wire2-jwt";
const PEER_CONTACT: &str = "native-sdk-peer@example.org";
const TLS_DIR: &str = "MP_TEST_NATIVE_WIRE2_TLS_DIR";

pub(super) struct Binding<'a> {
    pub(super) tenant: Uuid,
    pub(super) host: Uuid,
    pub(super) app: Uuid,
    pub(super) reference: &'a str,
}

pub(super) struct Gateway {
    process: Child,
    endpoint: String,
    public_key: String,
    jwt_envelope: String,
    certificate_key: String,
}

impl Gateway {
    /// Boots the standalone gateway under a separate restricted database login.
    pub(super) async fn start(
        admin: &mut PgConnection,
        auth_database: &reqwest::Url,
        directory: &Path,
        tls: &Path,
        cache: (&str, &str),
        kms: &LocalKmsEnvelope,
        binding: Binding<'_>,
    ) -> Self {
        let Binding {
            tenant,
            host,
            app,
            reference,
        } = binding;
        let role = format!("native_wire_{}", Uuid::new_v4().simple());
        admin
            .batch_execute(&format!(
                "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT ab_im_app TO {role};
             GRANT ab_im_worker TO {role} WITH INHERIT FALSE, SET TRUE;
             GRANT SELECT ON public.__diesel_schema_migrations TO ab_im_app;
             INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
                 VALUES ('{tenant}', {IM_APP_ID}, '{host}', 'production');
             UPDATE mp_miniapp.miniapp SET capabilities='[\"file\",\"im\"]',
                 approved_scopes=ARRAY['openid','im.session'] WHERE id='{app}';
             INSERT INTO mp_auth.scope_catalog
                 (scope, title_i18n, description_i18n, consent_required, tenant_disableable)
                 VALUES ('im.session', '{{\"en-US\":\"Messaging\"}}', '{{}}', true, true)
                 ON CONFLICT (scope) DO NOTHING;
             INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id)
                 VALUES ('{tenant}', '{app}', 'production', '{reference}');"
            ))
            .unwrap();
        let mut database = auth_database.clone();
        database.set_username(&role).unwrap();
        // libpq expects percent-escaped spaces in startup options.
        let mut query = database
            .query()
            .map(|query| format!("{query}&"))
            .unwrap_or_default();
        query.push_str("options=-c%20role%3Dab_im_app%20-c%20search_path%3Dab_im%2Cpublic");
        database.set_query(Some(&query));
        let jwt = [0x49; 32];
        let jwt_file = directory.join("im-jwt");
        fs::write(&jwt_file, jwt).unwrap();
        let jwt_envelope = STANDARD.encode(kms.wrap(JWT_WRAP_REF, &jwt).await.unwrap());
        let certificate_file = directory.join("device-certificate");
        fs::write(&certificate_file, [0x31; 32]).unwrap();
        let certificate_key = format!("local:{}", certificate_file.display());
        let noise_key = [0x71; 32];
        let noise = hex::encode(noise_key);
        let keys = ServerKeyManager::from_hex_list(&noise).unwrap();
        let keyset = directory.join("wire2.json");
        let signing = SigningKey::from_bytes(&[0x52; 32]);
        fs::write(
            &keyset,
            serde_json::to_vec(&keys.signed_key_set(1, &signing)).unwrap(),
        )
        .unwrap();
        let public_key = hex::encode(x25519_public(&noise_key));
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let endpoint = format!("wss://{address}/ws/integrated");
        let hosts = json!([{ "app_ref": reference, "app_id": IM_APP_ID, "tenant_id": tenant }]);
        let log = directory.join("gateway.log");
        let mut process = Command::new(absolute_fixture_path("MP_TEST_NATIVE_IM_GATEWAY_BIN"))
            .env_clear()
            .current_dir(directory)
            .env("RUN_MODE", "development")
            .env("RUST_LOG", "warn")
            .env("SERVER_HOST", "127.0.0.1")
            .env("SERVER_PORT", address.port().to_string())
            .env("APP_TLS_ENABLED", "true")
            .env("TLS_CERT_PATH", tls.join("cert.pem"))
            .env("TLS_KEY_PATH", tls.join("tls.key"))
            .env("IM_JWT_KEY_FILE", jwt_file)
            .env("DATABASE_URL", database.as_str())
            .env("REDIS_URL", cache.0)
            .env("REDIS_KEY_PREFIX", cache.1)
            .env("MP_IM_POD_UID", Uuid::new_v4().to_string())
            .env("UPDATES_CLUSTER_TOTAL_SHARDS", "2")
            .env("MP_WIRE2_SERVER_STATIC_KEYS", noise)
            .env("MP_WIRE2_SIGNED_KEYSET", keyset)
            .env("MP_WIRE2_ENVELOPE_V2_HOSTS", hosts.to_string())
            .stderr(fs::File::create(&log).unwrap())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let cert =
            reqwest::Certificate::from_pem(&fs::read(tls.join("cert.pem")).unwrap()).unwrap();
        let client = reqwest::Client::builder()
            .no_proxy()
            .add_root_certificate(cert)
            .timeout(Duration::from_secs(1))
            .build()
            .unwrap();
        let ready = format!("https://{address}/api/v1/health/ready");
        let started = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                if process.try_wait().unwrap().is_some() {
                    return false;
                }
                if let Ok(response) = client.get(&ready).send().await {
                    if let Ok(body) = response.json::<serde_json::Value>().await {
                        if body["checks"]["im"]["status"] == "ok"
                            && body["checks"]["redis"]["status"] == "ok"
                        {
                            return true;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await;
        assert_eq!(
            started.ok(),
            Some(true),
            "gateway readiness: {}",
            fs::read_to_string(log).unwrap()
        );
        Self {
            process,
            endpoint,
            public_key,
            jwt_envelope,
            certificate_key,
        }
    }

    /// Configures the real Auth surface with the gateway key and KMS-wrapped shared signer.
    pub(super) fn auth_settings(&self) -> [(&str, &str); 5] {
        [
            ("IM_WIRE2_ENDPOINT", &self.endpoint),
            ("IM_WIRE2_SERVER_PUBLIC_KEY", &self.public_key),
            ("IM_JWT_WRAP_KEY_REF", JWT_WRAP_REF),
            ("JWT_SECRET_IM", &self.jwt_envelope),
            ("DEVICE_CERT_SIGNING_KEY_REF", &self.certificate_key),
        ]
    }

    /// Stops this test's gateway only.
    pub(super) async fn stop(mut self) {
        self.process.kill().await.unwrap();
    }
}

#[derive(QueryableByName)]
struct DurableWire2State {
    #[diesel(sql_type = Jsonb)]
    counts: serde_json::Value,
}

#[derive(QueryableByName)]
struct UserWire2Authority {
    #[diesel(sql_type = BigInt)]
    im_user_id: i64,
}

/// Reads the same paired bearer and device authority the real gateway checks.
fn active_im_authorities(stack: &mut NativeAccountStack) -> Vec<i64> {
    let tenant = stack.tenant;
    stack
        .admin
        .transaction(|conn| {
            diesel::sql_query("SELECT set_config('ab.tenant_id', $1, true)")
                .bind::<Text, _>(tenant.to_string())
                .execute(conn)?;
            diesel::sql_query(
                "SELECT u.im_user_id FROM mp_auth.access_token a
             JOIN mp_auth.device_session d ON d.tenant_id=a.tenant_id AND d.user_id=a.user_id
             JOIN mp_im.user_map u ON u.tenant_id=a.tenant_id AND u.mp_user_id=a.user_id
             JOIN ab_im.device_ids i ON i.device_key_id=d.device_key_id
             CROSS JOIN LATERAL mp_im.read_platform_wire2_user_session(
                 a.tenant_id, a.im_session_id, d.im_session_id, $2, u.im_user_id, i.device_id, now()
             ) live
             WHERE a.tenant_id=$1 AND a.im_session_id IS NOT NULL AND d.im_session_id IS NOT NULL
             ORDER BY u.im_user_id",
            )
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(IM_APP_ID)
            .load::<UserWire2Authority>(conn)
        })
        .unwrap()
        .into_iter()
        .map(|authority| authority.im_user_id)
        .collect()
}

struct AllowMessaging;

#[async_trait::async_trait]
impl ConsentUi for AllowMessaging {
    /// Grants exactly the messaging scope displayed by the production issuer.
    async fn decide(&self, prompt: ConsentPrompt) -> SdkResult<ConsentDecision> {
        let granted_scopes: Vec<_> = prompt.scopes.into_iter().map(|scope| scope.scope).collect();
        assert_eq!(granted_scopes, ["im.session"]);
        Ok(ConsentDecision::Approve { granted_scopes })
    }
}

/// Gives each host its own device signing key, Noise key, and local storage.
async fn host_sdk(stack: &NativeAccountStack, name: &str, seed: u8) -> Arc<MpSdk> {
    let endpoint = stack.wire2.as_ref().unwrap().endpoint.parse().unwrap();
    MpSdkBuilder::new(MpConfig {
        host_key: stack.credential.host_key.clone(),
        host_secret: stack.credential.secret.clone(),
        base_url: stack.origin.clone(),
        storage_root: stack.directory.path().join(name),
    })
    .auth_issuer(stack.auth_origin.clone())
    .identity(HostIdentity::Native)
    .device(
        name,
        "ios",
        Arc::new(FixtureSigner(SigningKey::from_bytes(&[seed; 32]))),
    )
    .consent_ui(Arc::new(AllowMessaging))
    .im_wire2_with_expected_gateway(&stack.app_ref, [seed + 1; 32], endpoint)
    .unwrap()
    .build()
    .await
    .unwrap()
}

/// Registers a platform-native user through the actual notification worker.
async fn register(stack: &mut NativeAccountStack, sdk: &MpSdk, contact: &str) -> String {
    let account = sdk.native_account().unwrap();
    account
        .request_code(contact, NativeOtpPurpose::Register)
        .await
        .unwrap();
    let code = stack.next_code_for(contact).await;
    account
        .register(contact, NativeLoginIdKind::Email, PASSWORD, &code)
        .await
        .unwrap()
}

/// Checks both typed events and the sender's committed outbox receipt.
async fn deliver(
    sender: &AppImSession,
    sender_events: &mut AppImMessages,
    recipient: &mut AppImMessages,
    conversation: &str,
    expected_seq: i64,
    text: &str,
) {
    let send_id = Uuid::now_v7();
    sender
        .queue_text(conversation, send_id, text.to_owned())
        .await
        .unwrap();
    let author_user_id = sender.user_id().unwrap();
    for (events, outgoing) in [(recipient, false), (sender_events, true)] {
        let event = tokio::time::timeout(Duration::from_secs(10), events.next())
            .await
            .expect("host received a committed Wire2 update");
        assert_eq!(
            event,
            Some(AppImMessageEvent::Message(AppImMessage {
                conversation: conversation.to_owned(),
                conv_seq: expected_seq,
                author_user_id,
                outgoing,
                text: Some(text.to_owned()),
            }))
        );
    }
    require_send_receipt(sender, send_id, expected_seq).await;
}

/// Checks the sequence in the sender's persisted outbox receipt.
async fn require_send_receipt(sender: &AppImSession, send_id: Uuid, expected_seq: i64) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match sender.outbox_status(send_id).await.unwrap().unwrap() {
                AppOutboxStatus::Sent(receipt) => {
                    assert_eq!(receipt.key.unwrap().conv_seq, expected_seq);
                    break;
                }
                AppOutboxStatus::Rejected { code } => panic!("Wire2 rejected delivery: {code}"),
                AppOutboxStatus::Queued => tokio::time::sleep(Duration::from_millis(25)).await,
            }
        }
    })
    .await
    .expect("sender applied the committed send receipt");
}

/// Drives the same SDK instances from native sign-in to bidirectional messaging and sign-out.
async fn exercise(tls: &Path) {
    let mut stack = NativeAccountStack::start_with(Some(tls)).await;
    let sender = host_sdk(&stack, "native-wire-sender", 0x42).await;
    let peer = host_sdk(&stack, "native-wire-peer", 0x58).await;
    let sender_ref = register(&mut stack, &sender, CONTACT).await;
    sender.on_host_logout().await.unwrap();
    let ticket = sender
        .prepare_launch(&stack.app_ref)
        .await
        .unwrap()
        .ticket
        .unwrap();
    let launch = BindOptions {
        launch_ticket: &ticket,
        host_user_token: None,
    };
    let Err(error) = sender.bind_app(&stack.app_ref, launch).await else {
        panic!("anonymous host was allowed to bind a native account");
    };
    assert_eq!(error.error_code(), 9011);
    assert_eq!(
        sender
            .native_account()
            .unwrap()
            .login(CONTACT, NativeLoginProof::Password(PASSWORD))
            .await
            .unwrap(),
        sender_ref
    );
    let bound = sender.bind_app(&stack.app_ref, launch).await.unwrap();
    assert_eq!(bound.user_ref().unwrap(), sender_ref);
    let peer_ref = register(&mut stack, &peer, PEER_CONTACT).await;
    let peer_ticket = peer
        .prepare_launch(&stack.app_ref)
        .await
        .unwrap()
        .ticket
        .unwrap();
    let peer_bound = peer
        .bind_app(
            &stack.app_ref,
            BindOptions {
                launch_ticket: &peer_ticket,
                host_user_token: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(peer_bound.user_ref().unwrap(), peer_ref);

    for app in [&bound, &peer_bound] {
        let Err(error) = app.im().await else {
            panic!("IM accepted a user without consent");
        };
        assert_eq!(error.error_code(), 3413);
        let grant = app
            .authorize(&["im.session"], Prompt::Consent)
            .await
            .unwrap();
        assert_eq!(grant.granted_scopes, ["im.session"]);
    }
    let left = bound.im().await.unwrap();
    let right = peer_bound.im().await.unwrap();
    let left_id = left.user_id().unwrap();
    let right_id = right.user_id().unwrap();
    assert!(left_id > 0 && right_id > 0 && left_id != right_id);
    let conversation = format!("dm:{}:{}", left_id.min(right_id), left_id.max(right_id));
    let mut left_events = bound.subscribe_im_messages().unwrap();
    let mut right_events = peer_bound.subscribe_im_messages().unwrap();
    deliver(
        &left,
        &mut left_events,
        &mut right_events,
        &conversation,
        1,
        "native to peer",
    )
    .await;
    deliver(
        &right,
        &mut right_events,
        &mut left_events,
        &conversation,
        2,
        "peer to native",
    )
    .await;

    assert_eq!(
        active_im_authorities(&mut stack),
        [left_id.min(right_id), left_id.max(right_id)]
    );
    sender.on_host_logout().await.unwrap();
    assert_eq!(active_im_authorities(&mut stack), [right_id]);
    peer.on_host_logout().await.unwrap();
    assert!(active_im_authorities(&mut stack).is_empty());
    assert_eq!(sender.readiness().account, AccountState::Unbound);
    assert_eq!(peer.readiness().account, AccountState::Unbound);
    assert!(left.user_id().is_err() && right.user_id().is_err());
    tokio::time::timeout(Duration::from_secs(1), async {
        assert!(left_events.next().await.is_none() && right_events.next().await.is_none());
    })
    .await
    .expect("sign-out closed both message streams");
    sender.shutdown().await.unwrap();
    peer.shutdown().await.unwrap();

    verify_durable(&mut stack, &conversation, 2);
    stack.stop().await;
    println!("NATIVE_ACCOUNT_WIRE2_PASS users=2 online=2 receipts=2 revoked_hosts=2");
}

/// Verifies both successful account grants and both committed sides of the conversation.
fn verify_durable(stack: &mut NativeAccountStack, conversation: &str, consumed_codes: i32) {
    let durable = diesel::sql_query(
        "SELECT jsonb_build_object(
             'native_accounts', (SELECT count(*) FROM mp_auth.mp_user WHERE tenant_id=$1 AND source='native'),
             'otp_challenges', (SELECT count(*) FROM mp_auth.native_otp_challenge WHERE tenant_id=$1),
             'consumed_codes', (SELECT count(*) FROM mp_auth.native_otp_challenge
                 WHERE tenant_id=$1 AND consumed_at IS NOT NULL),
             'consents', (SELECT count(*) FROM mp_auth.consent
                 WHERE tenant_id=$1 AND 'im.session'=ANY(scopes)),
             'im_credentials', (SELECT count(*) FROM mp_auth.access_token
                 WHERE tenant_id=$1 AND im_session_id IS NOT NULL AND 'im.session'=ANY(scopes)),
             'active_device_sessions', (SELECT count(*) FROM mp_auth.device_session
                 WHERE tenant_id=$1 AND revoked_at IS NULL),
             'bound_devices', (SELECT count(*) FROM mp_auth.device_key
                 WHERE tenant_id=$1 AND user_id IS NOT NULL),
             'messages', (SELECT count(*) FROM ab_im.im_messages
                 WHERE tenant_id=$1 AND conversation_id=$2),
             'message_authors', (SELECT count(DISTINCT sender_user_id) FROM ab_im.im_messages
                 WHERE tenant_id=$1 AND conversation_id=$2)
         ) AS counts",
    ).bind::<SqlUuid,_>(stack.tenant).bind::<Text,_>(&conversation)
        .get_result::<DurableWire2State>(&mut stack.admin).unwrap();
    assert_eq!(
        durable.counts,
        json!({
            "native_accounts": 2,
            "otp_challenges": consumed_codes,
            "consumed_codes": consumed_codes,
            "consents": 2,
            "im_credentials": 2,
            "active_device_sessions": 0,
            "bound_devices": 0,
            "messages": 2,
            "message_authors": 2,
        }),
        "the message, consent, OTP, and sign-out state must persist",
    );
}

/// Resolves the public platform reference for the account rendered by the Android IM screen.
pub(super) fn native_user_reference(stack: &mut NativeAccountStack, account: i64) -> String {
    #[derive(QueryableByName)]
    struct NativeUser {
        #[diesel(sql_type = Text)]
        user_ref: String,
    }

    assert!(account > 0 && stack.wire2.is_some());
    diesel::sql_query(
        "SELECT u.user_ref FROM mp_im.user_map m
         JOIN mp_auth.mp_user u ON u.tenant_id=m.tenant_id AND u.id=m.mp_user_id
         WHERE m.tenant_id=$1 AND m.im_user_id=$2 AND u.source='native'",
    )
    .bind::<SqlUuid, _>(stack.tenant)
    .bind::<BigInt, _>(account)
    .get_result::<NativeUser>(&mut stack.admin)
    .unwrap()
    .user_ref
}

/// Replies to the mobile host's committed message through a separate authenticated SDK.
async fn reply_to_mobile(
    peer: &AppImSession,
    events: &mut AppImMessages,
    platform: &str,
) -> String {
    let event = tokio::time::timeout(Duration::from_secs(130), events.next())
        .await
        .expect("mobile host sent a private message");
    let Some(AppImMessageEvent::Message(message)) = event else {
        panic!("expected a committed mobile message, got {event:?}");
    };
    assert_eq!(message.conv_seq, 1);
    assert!(!message.outgoing);
    assert_eq!(message.text, Some(format!("{platform} to peer")));
    let peer_id = peer.user_id().unwrap();
    let host_id = message.author_user_id;
    assert!(host_id > 0 && host_id != peer_id);
    assert_eq!(
        message.conversation,
        format!("dm:{}:{}", host_id.min(peer_id), host_id.max(peer_id))
    );
    let id = Uuid::now_v7();
    peer.queue_text(&message.conversation, id, format!("peer to {platform}"))
        .await
        .unwrap();
    require_send_receipt(peer, id, 2).await;
    message.conversation
}

/// Runs a native mobile host against the same Auth, delivery and revocation checks.
async fn exercise_mobile(tls: &Path, platform: &str) {
    let mut stack = NativeAccountStack::start_with(Some(tls)).await;
    let peer_sdk = host_sdk(&stack, "mobile-wire-rust-peer", 0x58).await;
    let peer_user = register(&mut stack, &peer_sdk, PEER_CONTACT).await;
    let ticket = peer_sdk
        .prepare_launch(&stack.app_ref)
        .await
        .unwrap()
        .ticket
        .unwrap();
    let bound = peer_sdk
        .bind_app(
            &stack.app_ref,
            BindOptions {
                launch_ticket: &ticket,
                host_user_token: None,
            },
        )
        .await
        .unwrap();
    bound
        .authorize(&["im.session"], Prompt::Consent)
        .await
        .unwrap();
    let peer = bound.im().await.unwrap();
    let peer_id = peer.user_id().unwrap();
    let mut events = bound.subscribe_im_messages().unwrap();
    let mut command = if platform == "dart" {
        let mut dart = Command::new(std::env::var_os("MP_TEST_DART_BIN").expect("Dart runtime"));
        dart.args([
            "--packages=sdk/bindings-dart/.dart_tool/package_config.json",
            "sdk/bindings-dart/tool/native_account_wire2_smoke.dart",
        ]);
        dart
    } else {
        let mut node = Command::new("node");
        node.arg(format!(
            "sdk/bindings-ffi/tests/native-account/{platform}-fixture.mjs"
        ));
        node
    };
    command
        .env(
            "MP_TEST_NATIVE_MOBILE_WIRE",
            &stack.wire2.as_ref().unwrap().endpoint,
        )
        .env(
            "MP_TEST_NATIVE_MOBILE_CERT",
            fs::read_to_string(tls.join("cert.pem")).unwrap(),
        )
        .env("MP_TEST_NATIVE_MOBILE_PEER", peer_id.to_string());
    let (user, conversation) = tokio::join!(
        drive_host(&mut stack, command, platform, Duration::from_secs(150)),
        reply_to_mobile(&peer, &mut events, platform),
    );
    assert_ne!(user, peer_user);
    assert_eq!(active_im_authorities(&mut stack), [peer_id]);
    peer_sdk.on_host_logout().await.unwrap();
    peer_sdk.shutdown().await.unwrap();
    assert!(active_im_authorities(&mut stack).is_empty());
    let consumed_codes = if platform == "dart" { 3 } else { 2 };
    verify_durable(&mut stack, &conversation, consumed_codes);
    stack.stop().await;
    println!(
        "{}_NATIVE_ACCOUNT_WIRE2_PASS consent=approved online=2 receipts=2 revoked_hosts=2",
        platform.to_ascii_uppercase()
    );
}

/// Exercises the shipped iOS login and consent UI through a real private conversation.
#[actix_web::test]
#[ignore = "requires the built iOS simulator and standalone Wire2 gateway fixtures"]
async fn should_exchange_wire2_messages_after_ios_native_account_login() {
    if let Some(tls) = std::env::var_os(TLS_DIR) {
        exercise_mobile(Path::new(&tls), "ios").await;
        return;
    }
    run_with_tls(
        "native_account_live::wire2::should_exchange_wire2_messages_after_ios_native_account_login",
    )
    .await;
}

/// Exercises the shipped Android login and consent UI through a real private conversation.
#[actix_web::test]
#[ignore = "requires the installed Android instrumentation and standalone Wire2 gateway fixtures"]
async fn should_exchange_wire2_messages_after_android_native_account_login() {
    if let Some(tls) = std::env::var_os(TLS_DIR) {
        exercise_mobile(Path::new(&tls), "android").await;
        return;
    }
    run_with_tls(
        "native_account_live::wire2::should_exchange_wire2_messages_after_android_native_account_login",
    ).await;
}

/// Verifies the same path through the Rust SDK.
#[actix_web::test]
#[ignore = "requires the built standalone IM gateway and the isolated PostgreSQL and Redis fixture"]
async fn should_exchange_wire2_messages_after_native_account_login() {
    if let Some(tls) = std::env::var_os(TLS_DIR) {
        exercise(Path::new(&tls)).await;
        return;
    }
    run_with_tls(
        "native_account_live::wire2::should_exchange_wire2_messages_after_native_account_login",
    )
    .await;
}

/// Exercises Harmony's C ABI, N-API and host wrapper through the real Auth and Wire2 services.
#[actix_web::test]
#[ignore = "requires the built Harmony host addon and standalone Wire2 gateway fixtures"]
async fn should_exchange_wire2_messages_after_harmony_native_account_login() {
    if let Some(tls) = std::env::var_os(TLS_DIR) {
        exercise_mobile(Path::new(&tls), "harmony").await;
        return;
    }
    run_with_tls(
        "native_account_live::wire2::should_exchange_wire2_messages_after_harmony_native_account_login",
    )
    .await;
}

/// Drives Dart's isolate, shared C ABI and trusted ports through the local platform stack.
#[actix_web::test]
#[ignore = "requires Dart, its built platform library and standalone Wire2 gateway fixtures"]
async fn should_exchange_wire2_messages_after_dart_native_account_login() {
    if let Some(tls) = std::env::var_os(TLS_DIR) {
        exercise_mobile(Path::new(&tls), "dart").await;
        return;
    }
    run_with_tls(
        "native_account_live::wire2::should_exchange_wire2_messages_after_dart_native_account_login",
    )
    .await;
}

/// Installs the temporary loopback certificate only in this test's SDK subprocess.
async fn run_with_tls(test: &str) {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join("tls.conf");
    fs::write(&config,
        "[req]\nprompt = no\ndistinguished_name = dn\nx509_extensions = ext\n[dn]\nCN = localhost\n[ext]\nsubjectAltName = IP:127.0.0.1\nbasicConstraints = critical,CA:FALSE\n"
    ).unwrap();
    let cert = directory.path().join("cert.pem");
    let generated = Command::new("openssl")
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
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--include-ignored"])
        .env(TLS_DIR, directory.path())
        .env("SSL_CERT_FILE", cert)
        .kill_on_drop(true)
        .status()
        .await
        .unwrap();
    assert!(
        status.success(),
        "native account Wire2 subprocess exited with {status}"
    );
}
