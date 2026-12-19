//! F5 host-push credential contracts through the tenant HTTP surface and real PostgreSQL.
#![cfg(all(feature = "im", feature = "diesel-backend"))]

#[path = "support/console_doubles.rs"]
mod console_doubles;
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use actix_web::{test, web, App};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::{BigInt, Binary, Bool, Jsonb, Nullable, Text, Uuid as SqlUuid},
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_contract::{
    MethodSpec, TenantHostAppsPushCredentialsDelete, TenantHostAppsPushCredentialsPut,
    TenantInboxList, TenantInboxMarkRead,
};
use mp_server::{
    repository::{diesel_impl::TenantTx, DevicePushProvider, DevicePushTokenScope},
    roles::Surface,
    security::kms::{KmsEnvelope, LocalKmsEnvelope},
    services::device_token_registration::resolve_device_push_registration_mode,
    surfaces::{self, console::ConsolePrincipal, push_credentials::PushCredentialRuntime},
    updates::push::{
        credential_source::{HostScopedPushProvider, PostgresCredentialSource},
        provider::{
            CredentialSource, CredentialSourceError, ExternalPushProvider, HostPushCredentialScope,
            HostPushProvider, PushPayload, PushResult, SharedExternalPushProvider,
        },
        test_resolved_device_push_token, ExternalPushFailureRecord, ExternalPushFailureStatus,
        ExternalPushFailureStore, ExternalPushRetryWorker, ExternalPushRetryWorkerConfig,
        InMemoryExternalPushFailureStore, InMemoryExternalPushTokenResolver,
    },
    updates::types::PushType,
    worker::SystemClock,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use tracing::instrument::WithSubscriber;

const WRAPPING_KEY_REF: &str = "local:test-push-provider";
const CREDENTIAL_SENTINEL: &str = "MP_SENTINEL_PUSH_CREDENTIAL";

#[derive(QueryableByName)]
struct StoredCredential {
    #[diesel(sql_type = Binary)]
    credential_enc: Vec<u8>,
}

/// A Huawei registration uses the defined Huawei token number with no sandbox or payload secret.
#[actix_web::test]
async fn should_resolve_harmony_when_the_protocol_uses_huawei_token_type() {
    let mode = resolve_device_push_registration_mode(13, false, &[], true).unwrap();
    assert_eq!(mode.provider.as_str(), "harmony");
    assert!(mode.no_muted);
    assert!(!mode.app_sandbox && !mode.accepts_secret && !mode.apns_voip);
    assert!(resolve_device_push_registration_mode(13, true, &[], false).is_err());
    assert!(resolve_device_push_registration_mode(13, false, &[7], false).is_err());
}

#[derive(QueryableByName)]
struct AuditedMetadata {
    #[diesel(sql_type = Jsonb)]
    after: Value,
}

#[derive(QueryableByName)]
struct RevisionRow {
    #[diesel(sql_type = BigInt)]
    revision: i64,
    #[diesel(sql_type = Bool)]
    has_credential: bool,
}

#[derive(QueryableByName)]
struct RowCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct ImCredentialView {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    host_app_id: Option<uuid::Uuid>,
    #[diesel(sql_type = Bool)]
    active: bool,
    #[diesel(sql_type = Nullable<BigInt>)]
    revision: Option<i64>,
    #[diesel(sql_type = Nullable<Binary>)]
    credential_enc: Option<Vec<u8>>,
}

#[derive(QueryableByName)]
struct CredentialAlert {
    #[diesel(sql_type = BigInt)]
    recipient_user_id: i64,
    #[diesel(sql_type = Text)]
    title_key: String,
    #[diesel(sql_type = Jsonb)]
    params: Value,
}

#[derive(QueryableByName)]
struct HostUuid {
    #[diesel(sql_type = SqlUuid)]
    id: uuid::Uuid,
}

struct Fixture {
    owner: PgConnection,
    database_url: String,
    chains: surfaces::SurfaceChains,
    kms: Arc<dyn KmsEnvelope>,
    runtime: web::Data<PushCredentialRuntime>,
}

impl Fixture {
    /// Creates a migrated database, tenant console scope and restricted identity pool.
    fn new() -> Self {
        let key = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(key.path(), [82; 32]).unwrap();
        let kms = Arc::new(LocalKmsEnvelope::from_file("development", key.path()).unwrap());
        Self::with_kms(kms, WRAPPING_KEY_REF)
    }

    /// Uses the same tenant writer and database roles with a selected wrapping backend.
    fn with_kms(kms: Arc<dyn KmsEnvelope>, reference: &str) -> Self {
        let url = pg_test_db::fresh_database_url("host_push_credentials");
        let mut owner = PgConnection::establish(&url).unwrap();
        let tenant = console_doubles::TENANT;
        owner
            .batch_execute(&format!(
                "INSERT INTO public.tenants(id, name, domain, state)
                 VALUES ('{tenant}', 'Push fixture', 'push-fixture.test', 'active');
             INSERT INTO public.users(id, tenant_id, username, email, password_hash)
                 VALUES (1, '{tenant}', 'fixture-host-admin', 'push@fixture.test', 'fixture');
             WITH host AS (
                 INSERT INTO mp_identity.host_app (tenant_id, host_ref, name, platforms)
                 VALUES ('{tenant}', 'fixture-push-host', 'Push host', ARRAY['ios']) RETURNING id
             )
             INSERT INTO mp_identity.host_app_admin (host_app_id, user_id)
             SELECT id, 1 FROM host;
             INSERT INTO mp_identity.host_app (tenant_id, host_ref, name, platforms)
             VALUES ('{tenant}', 'fixture-other-host', 'Another host', ARRAY['ios']);"
            ))
            .unwrap();
        let chains = console_doubles::chains(Arc::new(console_doubles::RecordingChecker {
            allow: [
                TenantHostAppsPushCredentialsPut::ID,
                TenantHostAppsPushCredentialsDelete::ID,
            ]
            .into_iter()
            .map(|method| ("u:1".into(), tenant.to_string(), method.into()))
            .collect(),
            ..Default::default()
        }));
        let role_url = format!("{url}&options=-c%20role%3Dmp_identity_app");
        let pool = Pool::builder()
            .max_size(1)
            .build(ConnectionManager::new(role_url))
            .unwrap();
        let runtime =
            PushCredentialRuntime::new(pool, kms.clone(), reference, Arc::new(SystemClock));
        Self {
            owner,
            database_url: url,
            chains,
            kms,
            runtime: web::Data::new(runtime),
        }
    }

    /// Sends a credential operation through the normal tenant surface middleware.
    async fn send(&self, request: test::TestRequest) -> Value {
        let app = test::init_service(App::new().app_data(self.runtime.clone()).configure(|cfg| {
            surfaces::configure(
                cfg,
                &BTreeSet::from([Surface::Console]),
                &self.chains,
                surfaces::mount_all,
            )
        }))
        .await;
        test::call_and_read_body_json(
            &app,
            request
                .insert_header(("Authorization", "Bearer tenant-admin"))
                .to_request(),
        )
        .await
    }
}

/// The console writes through one policy and the independent credential source reads through another.
#[actix_web::test]
#[ignore = "requires isolated PostgreSQL and MP_TEST_VAULT_TRANSIT_* TLS fixture settings"]
async fn should_round_trip_vault_backed_push_credential_between_roles() {
    use mp_kernel::kms::vault::VaultTransit;

    let address = std::env::var("MP_TEST_VAULT_TRANSIT_ADDR").unwrap();
    let ca_file =
        std::path::PathBuf::from(std::env::var_os("MP_TEST_VAULT_TRANSIT_CA_FILE").unwrap());
    let connect = |name| -> Arc<dyn KmsEnvelope> {
        let token = std::env::var(name).unwrap();
        Arc::new(
            VaultTransit::new("staging", &address, &token, None, None, Some(&ca_file)).unwrap(),
        )
    };
    let reference = "vault:im-push";
    let writer = connect("MP_TEST_VAULT_TRANSIT_WRITER");
    let reader = connect("MP_TEST_VAULT_TRANSIT_READER");
    assert!(reader.wrap(reference, b"synthetic secret").await.is_err());
    let mut fixture = Fixture::with_kms(writer, reference);
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        1
    );
    fixture
        .owner
        .batch_execute(
            "INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         SELECT tenant_id, 740, id, 'production' FROM mp_identity.host_app
         WHERE host_ref = 'fixture-push-host'",
        )
        .unwrap();
    let stored = diesel::sql_query("SELECT credential_enc FROM mp_identity.push_credential")
        .get_result::<StoredCredential>(&mut fixture.owner)
        .unwrap();
    assert!(stored.credential_enc.starts_with(b"vault:v"));
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(format!(
            "{}&options=-c%20role%3Dab_im_app",
            fixture.database_url,
        )))
        .unwrap();
    let source = PostgresCredentialSource::new(pool, Some((reader, reference.into())));
    configured(
        source
            .resolve(console_doubles::TENANT, 740, DevicePushProvider::Apns)
            .await
            .unwrap(),
    );
}

/// Extracts a provider created from a real host credential for identity comparisons.
fn configured(result: HostPushProvider) -> SharedExternalPushProvider {
    let HostPushProvider::Configured { provider, .. } = result else {
        panic!("active host credential should configure its provider");
    };
    assert!(provider.is_available());
    provider
}

#[derive(Debug, Default)]
struct LegacyPushCounter(AtomicUsize);

#[async_trait::async_trait]
impl ExternalPushProvider for LegacyPushCounter {
    fn name(&self) -> &str {
        "apns"
    }

    async fn send(&self, _token: &str, _payload: &PushPayload) -> PushResult {
        self.0.fetch_add(1, Ordering::Relaxed);
        PushResult::Sent
    }

    fn is_available(&self) -> bool {
        true
    }
}

#[derive(Debug, Default)]
struct RecordedHostPush(Mutex<Option<PushPayload>>);

#[async_trait::async_trait]
impl ExternalPushProvider for RecordedHostPush {
    fn name(&self) -> &str {
        "apns"
    }

    async fn send(&self, _token: &str, payload: &PushPayload) -> PushResult {
        *self.0.lock().unwrap() = Some(payload.clone());
        PushResult::Sent
    }

    fn is_available(&self) -> bool {
        true
    }
}

struct ConfiguredHostFixture(Arc<RecordedHostPush>);

#[async_trait::async_trait]
impl CredentialSource for ConfiguredHostFixture {
    async fn resolve(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        provider: DevicePushProvider,
    ) -> Result<HostPushProvider, mp_server::updates::push::provider::CredentialSourceError> {
        Ok(HostPushProvider::Configured {
            provider: self.0.clone(),
            credential: HostPushCredentialScope {
                tenant_id,
                app_id,
                provider,
                host_app_id: uuid::Uuid::nil(),
                revision: 1,
            },
        })
    }
}

#[derive(Debug, Default)]
struct ReplayedApnsRejection(AtomicUsize);

#[async_trait::async_trait]
impl ExternalPushProvider for ReplayedApnsRejection {
    /// Selects the same vendor as the credential fixture and the retry record.
    fn name(&self) -> &str {
        "apns"
    }

    /// Replays the typed outcome of APNs InvalidProviderToken without contacting APNs.
    async fn send(&self, _token: &str, _payload: &PushPayload) -> PushResult {
        self.0.fetch_add(1, Ordering::Relaxed);
        PushResult::CredentialRejected
    }

    /// The replay will always respond to valid scoped delivery requests.
    fn is_available(&self) -> bool {
        true
    }
}

struct ReplayedCredentialSource {
    postgres: PostgresCredentialSource,
    vendor: Arc<ReplayedApnsRejection>,
}

#[async_trait::async_trait]
impl CredentialSource for ReplayedCredentialSource {
    /// Keeps the real credential scope, revision and cache while substituting the remote response.
    async fn resolve(
        &self,
        tenant_id: uuid::Uuid,
        app_id: i64,
        provider: DevicePushProvider,
    ) -> Result<HostPushProvider, CredentialSourceError> {
        Ok(
            match self.postgres.resolve(tenant_id, app_id, provider).await? {
                HostPushProvider::Configured { credential, .. } => HostPushProvider::Configured {
                    provider: self.vendor.clone(),
                    credential,
                },
                other => other,
            },
        )
    }

    /// Writes through the restricted PostgreSQL connection used in the deployed source.
    async fn notify_credential_rejected(
        &self,
        credential: HostPushCredentialScope,
    ) -> Result<(), CredentialSourceError> {
        self.postgres.notify_credential_rejected(credential).await
    }
}

/// First delivery and the retry worker notify the host admin for their respective credential revisions.
#[actix_web::test]
async fn should_notify_host_admin_on_initial_delivery_and_retry_rejection() {
    let mut fixture = Fixture::new();
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        1
    );
    fixture
        .owner
        .batch_execute(
            "INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
             SELECT tenant_id, 740, id, 'production' FROM mp_identity.host_app
             WHERE host_ref = 'fixture-push-host';
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
             SELECT tenant_id, 742, ab_im.legacy_ab_app_id(tenant_id, 742), 'production'
             FROM mp_identity.host_app WHERE host_ref = 'fixture-push-host';",
        )
        .unwrap();
    let role_url = format!("{}&options=-c%20role%3Dab_im_app", fixture.database_url);
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(role_url))
        .unwrap();
    let vendor = Arc::new(ReplayedApnsRejection::default());
    let source = Arc::new(ReplayedCredentialSource {
        postgres: PostgresCredentialSource::new(
            pool,
            Some((fixture.kms.clone(), WRAPPING_KEY_REF.into())),
        ),
        vendor: vendor.clone(),
    });
    let dispatch = Arc::new(HostScopedPushProvider::new(
        DevicePushProvider::Apns,
        source,
        Some(vendor.clone()),
    ));
    let scope = DevicePushTokenScope {
        tenant_id: console_doubles::TENANT,
        app_id: 740,
        user_id: 11,
        device_id: 12,
    };
    let payload = PushPayload {
        title: None,
        body: None,
        data: Default::default(),
        badge: None,
        sound: None,
    };
    let notices = |db: &mut PgConnection| {
        diesel::sql_query("SELECT recipient_user_id, title_key, params FROM mp_notify.inbox_item
                            WHERE surface = 'tenant' AND kind = 'im.push_credential_rejected' ORDER BY id")
            .load::<CredentialAlert>(db).unwrap()
    };

    assert!(matches!(
        dispatch
            .send_scoped(&scope, "fixture-device", &payload)
            .await,
        PushResult::CredentialRejected
    ));
    let initial = notices(&mut fixture.owner);
    assert_eq!(
        initial.len(),
        1,
        "initial rejection should create an administrator notice"
    );
    assert_eq!(initial[0].recipient_user_id, 1);
    assert_eq!(initial[0].params["revision"], 1);

    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        2
    );
    let store = Arc::new(InMemoryExternalPushFailureStore::new(10));
    let mut pending = ExternalPushFailureRecord::terminal(
        740,
        11,
        vec![12],
        Some(12),
        PushType::PtsUpdate,
        "apns",
        "first attempt 503",
        0,
        "temporary",
    );
    pending.status = ExternalPushFailureStatus::Pending;
    pending.next_retry_at = Some(60);
    store.enqueue_retry(pending).unwrap();
    let resolver = Arc::new(InMemoryExternalPushTokenResolver::new());
    let mut token =
        test_resolved_device_push_token(740, 11, 12, DevicePushProvider::Apns, "fixture-device");
    token.scope.tenant_id = scope.tenant_id;
    resolver.insert(token);
    let retry = ExternalPushRetryWorker::new(
        store,
        resolver,
        vec![dispatch.clone()],
        ExternalPushRetryWorkerConfig::default(),
    );
    assert_eq!(retry.run_once(60).await.unwrap().terminal, 1);
    assert!(matches!(
        dispatch
            .send_scoped(
                &DevicePushTokenScope {
                    app_id: 742,
                    ..scope
                },
                "fixture-device",
                &payload
            )
            .await,
        PushResult::CredentialRejected
    ));
    let all = notices(&mut fixture.owner);
    assert_eq!(all.len(), 2, "retry should notify for the new revision and the legacy rejection should have no recipient");
    assert_eq!(all[1].recipient_user_id, 1);
    assert_eq!(
        all[1].params,
        json!({"host_ref":"fixture-push-host", "provider":"apns", "revision":2})
    );
    assert_eq!(vendor.0.load(Ordering::Relaxed), 3);

    fixture.owner.batch_execute(
        "REVOKE EXECUTE ON FUNCTION mp_im.enqueue_host_push_credential_alert(uuid,bigint,uuid,text,bigint) FROM ab_im_app",
    ).unwrap();
    assert!(matches!(
        dispatch
            .send_scoped(&scope, "fixture-device", &payload)
            .await,
        PushResult::CredentialRejected
    ));
    assert_eq!(notices(&mut fixture.owner).len(), 2);

    // Read the resulting notices through the tenant console rather than the owner connection.
    let tenant = scope.tenant_id;
    let other_tenant = uuid::Uuid::now_v7();
    let actors = [
        ("owner", tenant, 1),
        ("other-user", tenant, 2),
        ("other-tenant", other_tenant, 1),
    ];
    let mut chains = fixture.chains.clone();
    chains.console.verifier = Arc::new(console_doubles::TokenTable(
        actors
            .iter()
            .map(|(token, tenant_id, user_id)| {
                (
                    *token,
                    ConsolePrincipal {
                        tenant_id: *tenant_id,
                        user_id: *user_id,
                        aud: "mp-tenant".into(),
                        mfa_restricted: false,
                        identity: None,
                        locale: None,
                    },
                )
            })
            .collect(),
    ));
    chains.console.tenants = Arc::new(console_doubles::Tenants(
        [(tenant, "active"), (other_tenant, "active")].into(),
    ));
    chains.console.permissions = Arc::new(console_doubles::RecordingChecker {
        allow: actors
            .iter()
            .flat_map(|(_, tenant_id, user_id)| {
                [TenantInboxList::ID, TenantInboxMarkRead::ID]
                    .into_iter()
                    .map(move |method| {
                        (
                            format!("u:{user_id}"),
                            tenant_id.to_string(),
                            method.to_string(),
                        )
                    })
            })
            .collect(),
        ..Default::default()
    });
    fixture.owner.batch_execute(&format!(
        "INSERT INTO mp_notify.inbox_item(tenant_id, surface, recipient_user_id, kind, title_key, params)
            VALUES ('{tenant}', 'dev', 1, 'fixture.other_surface', 'notify.fixture', '{{}}');"
    )).unwrap();
    let role_url = format!("{}&options=-c%20role%3Dmp_notify_app", fixture.database_url);
    let inbox_pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<PgConnection>::new(role_url))
        .unwrap();
    let app = test::init_service(App::new().app_data(web::Data::new(inbox_pool)).configure(
        |cfg| {
            surfaces::configure(
                cfg,
                &BTreeSet::from([Surface::Console]),
                &chains,
                surfaces::mount_all,
            )
        },
    ))
    .await;
    let list = |token: &str, uri: &str| {
        test::TestRequest::get()
            .uri(uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };
    let inbox = "/api/v1/tenant/inbox";
    let first: Value = test::call_and_read_body_json(
        &app,
        list("owner", "/api/v1/tenant/inbox?unread=true&page_size=1"),
    )
    .await;
    assert_eq!(first["code"], 0, "the guarded tenant inbox must be mounted");
    assert_eq!(first["pagination"]["total"], 2);
    assert_eq!(
        first["data"][0]["title_key"],
        "notify.im.push_credential_rejected"
    );
    assert_eq!(first["data"][0]["params"]["revision"], 2);
    let id = first["data"][0]["id"].as_i64().unwrap();
    let oldest: Value = test::call_and_read_body_json(
        &app,
        list(
            "owner",
            "/api/v1/tenant/inbox?sort=created_at%3Aasc&page_size=1",
        ),
    )
    .await;
    assert_eq!(oldest["data"][0]["params"]["revision"], 1);
    let invalid: Value =
        test::call_and_read_body_json(&app, list("owner", "/api/v1/tenant/inbox?unread=maybe"))
            .await;
    assert_eq!(invalid["code"], 1001);
    let empty_page: Value = test::call_and_read_body_json(
        &app,
        list("owner", "/api/v1/tenant/inbox?page=3&page_size=1"),
    )
    .await;
    assert_eq!(empty_page["data"], json!([]));
    assert_eq!(empty_page["pagination"]["total"], 2);
    for token in ["other-user", "other-tenant"] {
        let hidden: Value = test::call_and_read_body_json(&app, list(token, inbox)).await;
        assert_eq!(hidden["data"], json!([]));
        assert_eq!(hidden["pagination"]["total"], 0);
    }
    let mark_read = |token: &str, fields: Value| {
        test::TestRequest::post()
            .uri("/api/v1/tenant/inbox:mark-read")
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(fields)
            .to_request()
    };
    for token in ["other-user", "other-tenant"] {
        let ignored: Value =
            test::call_and_read_body_json(&app, mark_read(token, json!({"ids":[id]}))).await;
        assert_eq!(ignored["data"]["updated"], 0);
    }
    let invalid: Value =
        test::call_and_read_body_json(&app, mark_read("owner", json!({"all":true,"ids":[id]})))
            .await;
    assert_eq!(invalid["code"], 1001);
    let updated: Value =
        test::call_and_read_body_json(&app, mark_read("owner", json!({"ids":[id]}))).await;
    assert_eq!(updated["data"]["updated"], 1);
    let repeated: Value =
        test::call_and_read_body_json(&app, mark_read("owner", json!({"ids":[id]}))).await;
    assert_eq!(repeated["data"]["updated"], 0);
    let remaining: Value =
        test::call_and_read_body_json(&app, list("owner", "/api/v1/tenant/inbox?unread=true"))
            .await;
    assert_eq!(remaining["pagination"]["total"], 1);
    assert_eq!(remaining["data"][0]["params"]["revision"], 1);
    let updated_all: Value =
        test::call_and_read_body_json(&app, mark_read("owner", json!({"all":true}))).await;
    assert_eq!(updated_all["data"]["updated"], 1);
    let unread: Value =
        test::call_and_read_body_json(&app, list("owner", "/api/v1/tenant/inbox?unread=true"))
            .await;
    assert_eq!(unread["pagination"]["total"], 0);
    let other_surface = diesel::sql_query(
        "SELECT count(*) FROM mp_notify.inbox_item
          WHERE surface = 'dev' AND kind = 'fixture.other_surface' AND read_at IS NULL",
    )
    .get_result::<RowCount>(&mut fixture.owner)
    .unwrap();
    assert_eq!(other_surface.count, 1);
}

/// Builds an APNs fixture request without putting credential material in the URL.
fn put(host: &str, provider: &str) -> test::TestRequest {
    test::TestRequest::put()
        .uri(&format!("/api/v1/tenant/host-apps/{host}/push/{provider}"))
        .set_json(json!({
            "team_id": "FIXTURE123",
            "key_id": "KEYFIXTURE",
            "topic": "test.example.ios",
            "private_key": CREDENTIAL_SENTINEL
        }))
}

/// Persists a host administrator's credential and returns only its revision.
#[actix_web::test]
async fn should_store_encrypted_credential_for_assigned_host_admin() {
    let mut fixture = Fixture::new();
    let log = tempfile::NamedTempFile::new().unwrap();
    let log_path = log.path().to_owned();
    let trace = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || {
            std::fs::OpenOptions::new()
                .append(true)
                .open(&log_path)
                .unwrap()
        })
        .finish();
    let body = fixture
        .send(put("fixture-push-host", "apns"))
        .with_subscriber(trace)
        .await;
    assert_eq!(body["code"], 0);
    assert_eq!(body["data"], json!({"revision": 1}));
    assert!(!body.to_string().contains(CREDENTIAL_SENTINEL));
    let stored = diesel::sql_query("SELECT credential_enc FROM mp_identity.push_credential")
        .get_result::<StoredCredential>(&mut fixture.owner)
        .unwrap();
    assert!(!stored
        .credential_enc
        .windows(CREDENTIAL_SENTINEL.len())
        .any(|window| window == CREDENTIAL_SENTINEL.as_bytes()));
    let opened = fixture
        .kms
        .unwrap(WRAPPING_KEY_REF, &stored.credential_enc)
        .await
        .unwrap();
    let original: Value = serde_json::from_slice(&opened).unwrap();
    assert_eq!(original["private_key"], CREDENTIAL_SENTINEL);
    let audit = diesel::sql_query(
        "SELECT after FROM mp_audit.audit_log WHERE action = 'push_credential.put'",
    )
    .get_result::<AuditedMetadata>(&mut fixture.owner)
    .unwrap();
    assert_eq!(audit.after["key_id"], "apns");
    assert!(!audit.after.to_string().contains(CREDENTIAL_SENTINEL));
    let observed = std::fs::read_to_string(log.path()).unwrap();
    assert!(observed.contains("wrapped secret with development KMS"));
    assert!(!observed.contains("MP_SENTINEL_"));
}

/// Deletes the key material while advancing the cache revision across reconfiguration.
#[actix_web::test]
async fn should_remove_material_and_advance_revision_when_host_credential_is_deleted() {
    let mut fixture = Fixture::new();
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        1
    );
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        2
    );
    for expected in [true, false] {
        let deleted = fixture
            .send(
                test::TestRequest::delete()
                    .uri("/api/v1/tenant/host-apps/fixture-push-host/push/apns"),
            )
            .await;
        assert_eq!(deleted["code"], 0);
        assert_eq!(deleted["data"], json!({"deleted": expected}));
    }
    let tombstone = diesel::sql_query(
        "SELECT revision, credential_enc IS NOT NULL AS has_credential FROM mp_identity.push_credential",
    )
    .get_result::<RevisionRow>(&mut fixture.owner)
    .unwrap();
    assert_eq!(tombstone.revision, 3);
    assert!(!tombstone.has_credential);
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        4
    );
    let audit = diesel::sql_query(
        "SELECT after FROM mp_audit.audit_log WHERE action = 'push_credential.delete'",
    )
    .get_result::<AuditedMetadata>(&mut fixture.owner)
    .unwrap();
    assert_eq!(audit.after["key_id"], "apns");
    assert!(!audit.after.to_string().contains(CREDENTIAL_SENTINEL));
}

/// A permitted host administrator still needs the selected host in their assignment.
#[actix_web::test]
async fn should_reject_credential_write_when_host_is_not_assigned() {
    let mut fixture = Fixture::new();
    let body = fixture.send(put("fixture-other-host", "apns")).await;
    assert_eq!(body["code"], 1103);
    let rows = diesel::sql_query("SELECT count(*) AS count FROM mp_identity.push_credential")
        .get_result::<RowCount>(&mut fixture.owner)
        .unwrap();
    assert_eq!(rows.count, 0);
}

/// Tenant-wide administration permits another host within the caller's own tenant.
#[actix_web::test]
async fn should_allow_credential_write_when_host_is_in_the_admins_tenant() {
    let mut fixture = Fixture::new();
    fixture
        .owner
        .batch_execute(&format!(
            "INSERT INTO public.casbin_rule (ptype, v0, v1, v2)
         VALUES ('g', 'u:1', 'tenant_admin', '{}')",
            console_doubles::TENANT
        ))
        .unwrap();
    let body = fixture.send(put("fixture-other-host", "apns")).await;
    assert_eq!(body["code"], 0);
    assert_eq!(body["data"], json!({"revision": 1}));
}

/// A failed transactional audit insert leaves no new credential material.
#[actix_web::test]
async fn should_roll_back_credential_when_its_audit_write_fails() {
    let mut fixture = Fixture::new();
    fixture
        .owner
        .batch_execute(
            "CREATE FUNCTION public.reject_test_push_credential_audit() RETURNS trigger
         LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture audit unavailable'; END; $$;
         CREATE TRIGGER reject_test_push_credential_audit BEFORE INSERT ON mp_audit.audit_log
         FOR EACH ROW WHEN (NEW.action = 'push_credential.put')
         EXECUTE FUNCTION public.reject_test_push_credential_audit();",
        )
        .unwrap();
    let body = fixture.send(put("fixture-push-host", "apns")).await;
    assert_eq!(body["code"], 1003);
    assert!(!body.to_string().contains(CREDENTIAL_SENTINEL));
    let rows = diesel::sql_query("SELECT count(*) AS count FROM mp_identity.push_credential")
        .get_result::<RowCount>(&mut fixture.owner)
        .unwrap();
    assert_eq!(rows.count, 0);
}

/// Provider names outside the published set are invalid even on an assigned host.
#[actix_web::test]
async fn should_reject_credential_write_when_provider_is_unknown() {
    let fixture = Fixture::new();
    let body = fixture.send(put("fixture-push-host", "unknown")).await;
    assert_eq!(body["code"], 1001);
    assert!(!body.to_string().contains(CREDENTIAL_SENTINEL));
}

/// Missing provider fields fail before a credential or audit record can be written.
#[actix_web::test]
async fn should_reject_apns_credential_when_required_fields_are_missing() {
    let mut fixture = Fixture::new();
    let body = fixture
        .send(
            test::TestRequest::put()
                .uri("/api/v1/tenant/host-apps/fixture-push-host/push/apns")
                .set_json(json!({"private_key": CREDENTIAL_SENTINEL})),
        )
        .await;
    assert_eq!(body["code"], 1001);
    assert!(!body.to_string().contains(CREDENTIAL_SENTINEL));
    let rows = diesel::sql_query("SELECT count(*) AS count FROM mp_identity.push_credential")
        .get_result::<RowCount>(&mut fixture.owner)
        .unwrap();
    assert_eq!(rows.count, 0);
    let audit = diesel::sql_query("SELECT count(*) AS count FROM mp_audit.audit_log")
        .get_result::<RowCount>(&mut fixture.owner)
        .unwrap();
    assert_eq!(audit.count, 0);
}

/// FCM and Harmony validate their own identity fields alongside the private key.
#[actix_web::test]
async fn should_require_provider_specific_strings_when_host_credentials_are_uploaded() {
    let fixture = Fixture::new();
    for (provider, field, valid) in [
        (
            "fcm",
            "client_email",
            json!({
                "client_email": "fixture@example.test", "project_id": "test-project", "private_key": CREDENTIAL_SENTINEL
            }),
        ),
        (
            "harmony",
            "sub_account",
            json!({
                "sub_account": "fixture-account", "project_id": "123456789", "key_id": "fixture-key", "private_key": CREDENTIAL_SENTINEL
            }),
        ),
    ] {
        let uri = format!("/api/v1/tenant/host-apps/fixture-push-host/push/{provider}");
        let mut invalid = valid.clone();
        invalid[field] = json!("   ");
        let rejected = fixture
            .send(test::TestRequest::put().uri(&uri).set_json(invalid))
            .await;
        assert_eq!(rejected["code"], 1001, "{provider} missing {field}");
        assert!(!rejected.to_string().contains("MP_SENTINEL_"));
        let accepted = fixture
            .send(test::TestRequest::put().uri(&uri).set_json(valid))
            .await;
        assert_eq!(accepted["data"], json!({"revision": 1}), "{provider}");
        assert!(!accepted.to_string().contains("MP_SENTINEL_"));
    }
}

/// IM can resolve a credential only through the app binding in its tenant transaction.
#[actix_web::test]
async fn should_limit_push_credential_lookup_to_the_authenticated_im_app() {
    let mut fixture = Fixture::new();
    let tenant = console_doubles::TENANT;
    let foreign = uuid::Uuid::now_v7();
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["code"],
        0
    );
    fixture
        .owner
        .batch_execute(&format!(
            "INSERT INTO public.tenants (id, name, domain, state)
         VALUES ('{foreign}', 'Other tenant', 'other-push.test', 'active');
         WITH foreign_host AS (
             INSERT INTO mp_identity.host_app (tenant_id, host_ref, name, platforms)
             VALUES ('{foreign}', 'fixture-foreign-host', 'Foreign host', ARRAY['ios'])
             RETURNING id, tenant_id
         )
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         SELECT tenant_id, 741, id, 'production' FROM foreign_host;
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         SELECT tenant_id, 740, id, 'production' FROM mp_identity.host_app
         WHERE host_ref = 'fixture-push-host';
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         VALUES ('{tenant}', 742, ab_im.legacy_ab_app_id('{tenant}', 742), 'production');
         SET ROLE ab_im_app;"
        ))
        .unwrap();
    assert!(fixture
        .owner
        .batch_execute("SELECT * FROM mp_identity.push_credential")
        .is_err());
    let read = |db: &mut PgConnection, tenant, app, provider| {
        diesel::sql_query("SELECT * FROM mp_im.read_host_push_credential($1, $2, $3)")
            .bind::<SqlUuid, _>(tenant)
            .bind::<BigInt, _>(app)
            .bind::<diesel::sql_types::Text, _>(provider)
            .load::<ImCredentialView>(db)
    };
    assert!(read(&mut fixture.owner, tenant, 740, "apns")
        .unwrap()
        .is_empty());
    TenantTx::run_for_app(&mut fixture.owner, 740, |db, tenant| {
        let own = read(db, tenant, 740, "apns")?;
        assert_eq!(own.len(), 1);
        assert!(own[0].host_app_id.is_some() && own[0].active);
        assert_eq!(own[0].revision, Some(1));
        assert!(own[0].credential_enc.is_some());
        let missing = read(db, tenant, 740, "fcm")?;
        assert_eq!(missing.len(), 1);
        assert!(missing[0].revision.is_none() && missing[0].credential_enc.is_none());
        assert!(read(db, foreign, 741, "apns")?.is_empty());
        assert!(read(db, tenant, 741, "apns")?.is_empty());
        assert!(read(db, tenant, 740, "unknown")?.is_empty());
        Ok(())
    })
    .unwrap();
    TenantTx::run_for_app(&mut fixture.owner, 742, |db, tenant| {
        let legacy = read(db, tenant, 742, "apns")?;
        assert_eq!(legacy.len(), 1);
        assert!(legacy[0].host_app_id.is_none() && !legacy[0].active);
        assert!(legacy[0].revision.is_none() && legacy[0].credential_enc.is_none());
        Ok(())
    })
    .unwrap();
    fixture
        .owner
        .batch_execute(
            "RESET ROLE;
         UPDATE mp_identity.host_app SET state = 'suspended' WHERE host_ref = 'fixture-push-host';
         SET ROLE ab_im_app;",
        )
        .unwrap();
    TenantTx::run_for_app(&mut fixture.owner, 740, |db, tenant| {
        let suspended = read(db, tenant, 740, "apns")?;
        assert_eq!(suspended.len(), 1);
        assert!(suspended[0].host_app_id.is_some() && !suspended[0].active);
        assert!(suspended[0].revision.is_none() && suspended[0].credential_enc.is_none());
        Ok(())
    })
    .unwrap();
}

/// An active host credential revision generates one scoped inbox item per active host admin.
#[actix_web::test]
async fn should_enqueue_one_credential_alert_for_each_active_assigned_host_admin() {
    let mut fixture = Fixture::new();
    let tenant = console_doubles::TENANT;
    let foreign = uuid::Uuid::now_v7();
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["code"],
        0
    );
    fixture
        .owner
        .batch_execute(&format!(
            "INSERT INTO public.tenants (id, name, domain, state)
            VALUES ('{foreign}', 'Foreign', 'foreign-alert.test', 'active');
         INSERT INTO public.users (id, tenant_id, username, email, password_hash, is_active)
            VALUES (2, '{tenant}', 'other-admin', 'other@fixture.test', 'fixture', true),
                   (3, '{tenant}', 'another-admin', 'another@fixture.test', 'fixture', true),
                   (4, '{tenant}', 'inactive-admin', 'inactive@fixture.test', 'fixture', false),
                   (5, '{foreign}', 'foreign-admin', 'foreign@fixture.test', 'fixture', true);
         INSERT INTO mp_identity.host_app_admin (host_app_id, user_id)
            SELECT id, assignee FROM mp_identity.host_app
              CROSS JOIN unnest(ARRAY[3,4,5]::bigint[]) AS assignee
            WHERE host_ref = 'fixture-push-host';
         INSERT INTO mp_identity.host_app_admin (host_app_id, user_id)
            SELECT id, 2 FROM mp_identity.host_app WHERE host_ref = 'fixture-other-host';
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
            SELECT tenant_id, 740, id, 'production' FROM mp_identity.host_app
            WHERE host_ref = 'fixture-push-host';"
        ))
        .unwrap();

    let host = diesel::sql_query(
        "SELECT ab_app_id AS id FROM ab_im.tenant_app_id_mappings WHERE app_id = 740",
    )
    .get_result::<HostUuid>(&mut fixture.owner)
    .unwrap()
    .id;
    fixture.owner.batch_execute("SET ROLE ab_im_app").unwrap();
    let alert = |db: &mut PgConnection, tenant, app, expected_host, revision| {
        diesel::sql_query(
            "SELECT mp_im.enqueue_host_push_credential_alert($1, $2, $3, 'apns', $4) AS count",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(app)
        .bind::<SqlUuid, _>(expected_host)
        .bind::<BigInt, _>(revision)
        .get_result::<RowCount>(db)
        .map(|row| row.count)
    };
    assert_eq!(
        alert(&mut fixture.owner, tenant, 740, host, 1).expect("scoped IM inbox function"),
        0
    );
    assert!(fixture
        .owner
        .batch_execute("SELECT * FROM mp_notify.inbox_item")
        .is_err());
    TenantTx::run(&mut fixture.owner, foreign, |db| {
        assert_eq!(alert(db, tenant, 740, host, 1)?, 0);
        Ok(())
    })
    .unwrap();
    TenantTx::run(&mut fixture.owner, tenant, |db| {
        assert_eq!(alert(db, tenant, 741, host, 1)?, 0);
        assert_eq!(alert(db, tenant, 740, foreign, 1)?, 0);
        assert_eq!(alert(db, tenant, 740, host, 1)?, 2);
        assert_eq!(alert(db, tenant, 740, host, 1)?, 0);
        Ok(())
    })
    .unwrap();

    fixture.owner.batch_execute("RESET ROLE").unwrap();
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        2
    );
    fixture
        .owner
        .batch_execute(&format!(
            "INSERT INTO public.users (id, tenant_id, username, email, password_hash)
            VALUES (6, '{tenant}', 'late-admin', 'late@fixture.test', 'fixture');
         INSERT INTO mp_identity.host_app_admin (host_app_id, user_id) VALUES ('{host}', 6);"
        ))
        .unwrap();
    fixture.owner.batch_execute("SET ROLE ab_im_app").unwrap();
    TenantTx::run(&mut fixture.owner, tenant, |db| {
        assert_eq!(alert(db, tenant, 740, host, 1)?, 0);
        assert_eq!(alert(db, tenant, 740, host, 2)?, 3);
        Ok(())
    })
    .unwrap();
    fixture.owner.batch_execute("RESET ROLE").unwrap();
    let notices = diesel::sql_query(
        "SELECT recipient_user_id, title_key, params FROM mp_notify.inbox_item
          WHERE surface = 'tenant' AND kind = 'im.push_credential_rejected' ORDER BY id",
    )
    .load::<CredentialAlert>(&mut fixture.owner)
    .unwrap();
    assert_eq!(
        notices
            .iter()
            .map(|row| row.recipient_user_id)
            .collect::<Vec<_>>(),
        vec![1, 3, 1, 3, 6]
    );
    for (notice, revision) in notices.iter().zip([1, 1, 2, 2, 2]) {
        assert_eq!(notice.title_key, "notify.im.push_credential_rejected");
        assert_eq!(
            notice.params,
            json!({"host_ref":"fixture-push-host", "provider":"apns", "revision":revision})
        );
    }
}

/// Provider reuse follows durable revisions and handles a temporary lookup outage.
#[actix_web::test]
async fn should_replace_cached_provider_when_the_host_revises_its_credential() {
    let mut fixture = Fixture::new();
    let tenant = console_doubles::TENANT;
    fixture
        .owner
        .batch_execute(
            "INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         SELECT tenant_id, 740, id, 'production' FROM mp_identity.host_app
         WHERE host_ref = 'fixture-push-host';
         INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         SELECT tenant_id, 742, ab_im.legacy_ab_app_id(tenant_id, 742), 'production'
         FROM mp_identity.host_app WHERE host_ref = 'fixture-push-host'",
        )
        .unwrap();
    let pool = Pool::builder()
        .max_size(1)
        .connection_timeout(std::time::Duration::from_secs(1))
        .build(ConnectionManager::new(format!(
            "{}&options=-c%20role%3Dab_im_app",
            fixture.database_url
        )))
        .unwrap();
    let source = Arc::new(PostgresCredentialSource::new(
        pool.clone(),
        Some((fixture.kms.clone(), WRAPPING_KEY_REF.into())),
    ));
    let current = || source.resolve(tenant, 740, DevicePushProvider::Apns);
    assert!(matches!(
        current().await.unwrap(),
        HostPushProvider::Unconfigured
    ));
    assert!(matches!(
        source
            .resolve(tenant, 742, DevicePushProvider::Apns)
            .await
            .unwrap(),
        HostPushProvider::Legacy
    ));
    let legacy = Arc::new(LegacyPushCounter::default());
    let dispatch = HostScopedPushProvider::new(
        DevicePushProvider::Apns,
        source.clone(),
        Some(legacy.clone()),
    );
    let scope = DevicePushTokenScope {
        tenant_id: tenant,
        app_id: 740,
        user_id: 11,
        device_id: 12,
    };
    let payload = PushPayload {
        title: None,
        body: None,
        data: Default::default(),
        badge: None,
        sound: None,
    };
    assert!(matches!(
        dispatch
            .send_scoped(&scope, "fixture-device", &payload)
            .await,
        PushResult::Unavailable(_)
    ));
    assert!(matches!(
        dispatch
            .send_scoped(
                &DevicePushTokenScope {
                    app_id: 742,
                    ..scope
                },
                "fixture-device",
                &payload
            )
            .await,
        PushResult::Sent
    ));
    assert_eq!(legacy.0.load(Ordering::Relaxed), 1);
    assert!(source
        .resolve(uuid::Uuid::now_v7(), 740, DevicePushProvider::Apns)
        .await
        .is_err());
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        1
    );
    let first = configured(current().await.unwrap());
    assert!(Arc::ptr_eq(&first, &configured(current().await.unwrap())));
    {
        let _occupied = pool.get().unwrap();
        let result = dispatch
            .send_scoped(&scope, "fixture-device", &payload)
            .await;
        assert!(
            matches!(result, PushResult::Transient(ref reason) if reason == "host push credential unavailable: database"),
            "pool exhaustion must allow a retry, got {result:?}"
        );
        assert_eq!(legacy.0.load(Ordering::Relaxed), 1);
    }
    assert!(Arc::ptr_eq(&first, &configured(current().await.unwrap())));
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        2
    );
    let replaced = configured(current().await.unwrap());
    assert!(!Arc::ptr_eq(&first, &replaced));
    assert!(Arc::ptr_eq(
        &replaced,
        &configured(current().await.unwrap())
    ));

    let deleted = fixture
        .send(
            test::TestRequest::delete().uri("/api/v1/tenant/host-apps/fixture-push-host/push/apns"),
        )
        .await;
    assert_eq!(deleted["data"]["deleted"], true);
    assert!(matches!(
        current().await.unwrap(),
        HostPushProvider::Unconfigured
    ));
    assert_eq!(
        fixture.send(put("fixture-push-host", "apns")).await["data"]["revision"],
        4
    );
    assert!(!Arc::ptr_eq(
        &replaced,
        &configured(current().await.unwrap())
    ));
}

/// A platform host receives IM routing data and a content-free notification.
#[tokio::test]
async fn should_deliver_only_im_metadata_when_a_host_provider_is_configured() {
    let recorded = Arc::new(RecordedHostPush::default());
    let source = Arc::new(ConfiguredHostFixture(recorded.clone()));
    let dispatch = HostScopedPushProvider::new(DevicePushProvider::Apns, source, None);
    let scope = DevicePushTokenScope {
        tenant_id: console_doubles::TENANT,
        app_id: 740,
        user_id: 11,
        device_id: 12,
    };
    let original = PushPayload {
        title: Some("Private chat name".into()),
        body: Some("Private message text".into()),
        data: [
            ("session_ref".into(), "fixture-session".into()),
            ("unread".into(), "4".into()),
            ("sender_id".into(), "91".into()),
        ]
        .into(),
        badge: Some(4),
        sound: Some("default".into()),
    };
    assert!(matches!(
        dispatch
            .send_scoped(&scope, "fixture-device", &original)
            .await,
        PushResult::Sent
    ));
    let sent = recorded.0.lock().unwrap().take().unwrap();
    assert_eq!(
        sent.data,
        [
            ("type".into(), "im".into()),
            ("session_ref".into(), "fixture-session".into()),
            ("unread".into(), "4".into())
        ]
        .into()
    );
    assert_eq!(sent.title.as_deref(), Some("New message"));
    assert_eq!(sent.body, None);
    assert_eq!(sent.badge, Some(4));
}

/// The IM role builds Harmony delivery from the store's encrypted host service account.
#[actix_web::test]
async fn should_load_harmony_provider_from_the_host_service_account() {
    use aws_lc_rs::{
        encoding::AsDer,
        rsa::{KeyPair, KeySize},
    };
    use base64::{engine::general_purpose::STANDARD, Engine};

    let mut fixture = Fixture::new();
    fixture
        .owner
        .batch_execute(
            "INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, ab_app_id, environment)
         SELECT tenant_id, 740, id, 'production' FROM mp_identity.host_app
         WHERE host_ref = 'fixture-push-host'",
        )
        .unwrap();
    let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der: aws_lc_rs::encoding::Pkcs8V1Der = key.as_der().unwrap();
    let key_pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        STANDARD.encode(der.as_ref())
    );
    let put = test::TestRequest::put().uri("/api/v1/tenant/host-apps/fixture-push-host/push/harmony")
        .set_json(json!({"project_id":"123456789", "sub_account":"fixture-account", "key_id":"fixture-key-id", "private_key":key_pem}));
    assert_eq!(fixture.send(put).await["data"]["revision"], 1);
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::new(format!(
            "{}&options=-c%20role%3Dab_im_app",
            fixture.database_url
        )))
        .unwrap();
    let source = PostgresCredentialSource::new(pool, Some((fixture.kms, WRAPPING_KEY_REF.into())));
    let loaded = source
        .resolve(console_doubles::TENANT, 740, DevicePushProvider::Harmony)
        .await
        .unwrap();
    assert_eq!(configured(loaded).name(), "harmony");
}
