//! Native application-scoped transfer against the serving API and signed object storage.

use super::{seed_manifest_release, Durable, FixtureSigner, NativeAccountStack, CONTACT, PASSWORD};
use diesel::{
    connection::SimpleConnection,
    sql_types::{Text, Uuid as SqlUuid},
    RunQueryDsl,
};
use ed25519_dalek::{Signer, SigningKey};
use mp_kernel::ids::PublicIdKind;
use mp_sdk_ffi::{
    AppSession, AuthPrompt, ConsentCallback, ConsentDecision, ConsentPrompt, FileTransferStatus,
    MpConfig, MpSdk, MpSdkBuilder, NativeLoginIdKind, NativeOtpPurpose, PlatformConsentUi,
    PlatformDeviceSigner, PlatformMediaCompositionProcessor, SdkError, SdkModule,
    StorageBackendType,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

const MIME: &str = "text/plain";
const WRITE_SCOPE: &str = "file.write";
const READ_SCOPE: &str = "file.read";

impl PlatformDeviceSigner for FixtureSigner {
    /// Signs the server's device challenge through the native SDK port.
    fn sign_device(&self, input: Vec<u8>) -> Result<Vec<u8>, SdkError> {
        Ok(self.0.sign(&input).to_bytes().to_vec())
    }
}

struct AllowFiles;

impl PlatformConsentUi for AllowFiles {
    /// Approves the requested file permission presented by the local issuer.
    fn show_consent(&self, prompt: ConsentPrompt, callback: Arc<ConsentCallback>) {
        let granted_scopes: Vec<_> = prompt.scopes.into_iter().map(|scope| scope.scope).collect();
        assert!(granted_scopes == [WRITE_SCOPE] || granted_scopes == [READ_SCOPE]);
        callback.complete(ConsentDecision::Approve { granted_scopes });
    }
}

/// Registers one device and grants a file capability to its current application.
async fn open_host(
    stack: &mut NativeAccountStack,
    configure: impl FnOnce(&MpSdkBuilder),
) -> Arc<MpSdk> {
    let plan = Uuid::new_v4();
    let tenant = stack.tenant;
    let app = stack.app_ref.as_str();
    stack.admin.batch_execute(&format!(
        "INSERT INTO mp_saas.tenant_plan (id, name, max_file_mb, file_quota_gb)
             VALUES ('{plan}', 'Open upload SDK plan', 1, 1);
         UPDATE public.tenants SET plan_id='{plan}' WHERE id='{tenant}';
         UPDATE mp_miniapp.miniapp SET approved_scopes=ARRAY['openid','file.write','file.read']
             WHERE tenant_id='{tenant}' AND app_id='{app}';
         INSERT INTO mp_auth.scope_catalog
             (scope, title_i18n, description_i18n, consent_required, tenant_disableable)
             VALUES ('file.write', '{{\"en-US\":\"Write files\"}}', '{{}}', true, true)
             ON CONFLICT (scope) DO NOTHING;
         INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id)
             SELECT tenant_id, id, 'production', app_id FROM mp_miniapp.miniapp WHERE app_id='{app}';
         INSERT INTO mp_platform.platform_settings (key, value)
             VALUES ('file_content_types', '[\"text/plain\",\"video/mp4\",\"video/webm\"]');",
    )).unwrap();

    let signer = SigningKey::from_bytes(&[0x45; 32]);
    let builder = MpSdkBuilder::for_native_account(
        MpConfig {
            host_key: stack.credential.host_key.clone(),
            host_secret: stack.credential.secret.as_str().to_owned(),
            base_url: stack.origin.clone(),
            auth_issuer: Some(stack.auth_origin.clone()),
            storage_root: stack
                .directory
                .path()
                .join("open-file-sdk")
                .display()
                .to_string(),
            device_id: "native-open-file-device".into(),
            platform: "ios".into(),
            device_public_key: signer.verifying_key().to_bytes().to_vec(),
            virtual_file_prefix: Some(super::virtual_files::PREFIX.into()),
            im: None,
        },
        Arc::new(FixtureSigner(signer)),
    )
    .unwrap();
    builder.set_consent_ui(Arc::new(AllowFiles)).unwrap();
    configure(&builder);
    let sdk = builder.build().await.unwrap();
    sdk.request_native_otp(CONTACT.into(), NativeOtpPurpose::Register)
        .await
        .unwrap();
    let code = stack.next_code().await;
    sdk.register_native_account(
        CONTACT.into(),
        NativeLoginIdKind::Email,
        PASSWORD.into(),
        code.as_str().into(),
    )
    .await
    .unwrap();
    sdk
}

/// Takes a new launch ticket and wraps it in the native UniFFI session.
async fn bind(sdk: &MpSdk, app: &str) -> Arc<AppSession> {
    let launch = sdk.prepare_launch(app.into()).await.unwrap();
    sdk.bind_native_app(app.into(), launch.ticket.unwrap())
        .await
        .unwrap()
}

const COMPOSITION_SOURCE: &[u8] = b"\0\0\0\x18ftypisom\0\0\0\0isommp42";
const COMPOSITION_WEBM: &[u8] =
    include_bytes!("../../../../sdk/core/tests/fixtures/media/alpha-vp9.webm");
const COMPOSITION_RESULT: &[u8] = b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom";

struct FixtureComposition;

impl PlatformMediaCompositionProcessor for FixtureComposition {
    /// Opts into decoded frame staging for the fixture's MP4 timeline processor.
    fn probe_composition_capabilities_json(&self) -> Result<String, SdkError> {
        Ok(json!({"app_session":{"webm_frame_source":"sdk_png_v1"}}).to_string())
    }

    /// Requires the approved input to be staged independently from the output.
    fn compose_media_json(&self, envelope: String) -> Result<String, SdkError> {
        let envelope: serde_json::Value = serde_json::from_str(&envelope).unwrap();
        let request: serde_json::Value =
            serde_json::from_str(envelope["request_json"].as_str().unwrap()).unwrap();
        let source = std::path::Path::new(
            request["timeline"]["tracks"][0]["source"]["local_path"]
                .as_str()
                .unwrap(),
        );
        let output = std::path::Path::new(envelope["output_local_path"].as_str().unwrap());
        assert!(source.starts_with(output.parent().unwrap()));
        assert_eq!(std::fs::read(source).unwrap(), COMPOSITION_SOURCE);
        assert_eq!(
            request["timeline"]["tracks"][0]["time"]["source_start_ms"],
            150
        );
        assert_eq!(
            request["output"]["resolution"],
            json!({"width":320,"height":240})
        );
        let overlay = &request["timeline"]["tracks"][1]["source"];
        let sealed_webm = std::path::Path::new(overlay["local_path"].as_str().unwrap());
        assert!(sealed_webm.starts_with(source.parent().unwrap()));
        assert_eq!(std::fs::read(sealed_webm).unwrap(), COMPOSITION_WEBM);
        let manifest = &overlay["webm_frames"];
        assert_eq!(manifest["duration_us"], 200_000);
        let frames = manifest["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 2);
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(frame["at_us"], 100_000 * index);
            let png = std::path::Path::new(frame["local_path"].as_str().unwrap());
            assert!(png.starts_with(source.parent().unwrap()));
            assert!(std::fs::read(png)
                .unwrap()
                .starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        std::fs::write(output, COMPOSITION_RESULT).unwrap();
        Ok(
            json!({"engine":"fixture","output_local_path":output,"mime_type":"video/mp4"})
                .to_string(),
        )
    }

    /// This fixture completes synchronously after validating its source.
    fn cancel_composition_task(&self, _task_id: String) -> Result<bool, SdkError> {
        Ok(false)
    }
}

/// Publishes a source through the file API before admitting a ticket-scoped composition job.
#[actix_web::test]
async fn should_compose_from_files_owned_by_the_application_launch() {
    let mut stack = NativeAccountStack::start().await;
    let app_id = stack.app_ref.clone();
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"file\",\"media\"]'::jsonb WHERE app_id=$1",
    )
    .bind::<Text, _>(&app_id)
    .execute(&mut stack.admin)
    .unwrap();
    let resolver = super::virtual_files::Resolver::new(&stack);
    std::fs::create_dir_all(resolver.parent.join(&app_id)).unwrap();
    let sdk = open_host(&mut stack, |builder| {
        builder.set_path_resolver(resolver).unwrap();
        builder
            .set_media_composition_processor(Arc::new(FixtureComposition))
            .unwrap();
    })
    .await;
    let ticket = sdk
        .prepare_launch(app_id.clone())
        .await
        .unwrap()
        .ticket
        .unwrap();
    let app = sdk
        .bind_native_app(app_id.clone(), ticket.clone())
        .await
        .unwrap();
    for scope in [WRITE_SCOPE, READ_SCOPE] {
        app.auth()
            .unwrap()
            .authorize(vec![scope.into()], AuthPrompt::Consent)
            .await
            .unwrap();
    }
    let file = app
        .upload_file(
            "source.mp4".into(),
            "video/mp4".into(),
            COMPOSITION_SOURCE.to_vec(),
        )
        .await
        .unwrap();
    let webm = app
        .upload_file(
            "sticker.webm".into(),
            "video/webm".into(),
            COMPOSITION_WEBM.to_vec(),
        )
        .await
        .unwrap();
    let payload = json!({
        "timeline": {
            "duration_ms": 250,
            "canvas": {"width":320,"height":240},
            "tracks":[
                {"id":"base","kind":"video","source":{"file_id":file},
                 "time":{"start_ms":0,"duration_ms":250,"source_start_ms":150}},
                {"id":"sticker","kind":"webm","source":{"file_id":webm},
                 "transform":{"center":{"x":0.5,"y":0.5},"size":{"width":0.4,"height":0.4}}}
            ]
        },
        "output": {"container":"mp4", "resolution":{"width":320,"height":240}}
    });
    let mut malformed = payload.clone();
    malformed["timeline"]["tracks"][0]["source"]["local_path"] = json!("/private/input.mp4");
    let error = super::video::invoke_media(&sdk, &app_id, &ticket, "compose", malformed)
        .await
        .unwrap_err();
    assert_eq!(error["code"], 1103);
    let invalid_timeline = json!({"timeline":"invalid", "output":{"container":"mp4"}});
    let error = super::video::invoke_media(&sdk, &app_id, &ticket, "compose", invalid_timeline)
        .await
        .unwrap_err();
    assert_eq!(error["code"], 1001);
    let task = super::video::invoke_media(&sdk, &app_id, &ticket, "compose", payload)
        .await
        .unwrap();
    let result =
        super::video::terminal(&app.media().unwrap(), task["task_id"].as_str().unwrap()).await;
    assert_eq!(result.status, mp_sdk_ffi::MediaTaskStatus::Completed);
    let output = app
        .resolve_virtual_path(result.output_path.unwrap())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&output).unwrap(), COMPOSITION_RESULT);
    assert_eq!(
        std::fs::read_dir(std::path::Path::new(&output).parent().unwrap())
            .unwrap()
            .count(),
        1
    );
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// Uses the configured native host locale in the returned distribution manifest URL.
#[actix_web::test]
async fn should_use_the_native_host_locale_for_the_distributed_manifest() {
    let mut stack = NativeAccountStack::start().await;
    let sdk = open_host(&mut stack, |builder| {
        builder.set_locale("ja-JP".into()).unwrap();
    })
    .await;
    let launch = sdk.prepare_launch(stack.app_ref.clone()).await.unwrap();
    assert!(launch.allowed);
    let manifest = url::Url::parse(launch.manifest_url.as_deref().unwrap()).unwrap();
    assert_eq!(
        manifest
            .query_pairs()
            .find(|(name, _)| name == "lang")
            .unwrap()
            .1,
        "ja-JP"
    );
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// Adds the Store capability that the local distribution service puts in each launch ticket.
fn enable_store(stack: &mut NativeAccountStack) {
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"file\",\"store\"]' WHERE app_id=$1",
    )
    .bind::<diesel::sql_types::Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();
}

/// Enforces the configured native Store quota using an actual distribution ticket.
#[actix_web::test]
async fn should_enforce_the_configured_native_store_quota_after_real_launch() {
    let mut stack = NativeAccountStack::start().await;
    enable_store(&mut stack);
    let sdk = open_host(&mut stack, |builder| {
        builder.set_store_limit_bytes(4).unwrap()
    })
    .await;
    let launch = sdk.prepare_launch(stack.app_ref.clone()).await.unwrap();
    let session = sdk
        .bind_native_app(stack.app_ref.clone(), launch.ticket.unwrap())
        .await
        .unwrap();
    let store = session.store().unwrap();
    store.set("a".into(), vec![1; 3], None).await.unwrap();
    let info = store.info().await.unwrap();
    assert_eq!((info.keys, info.bytes, info.limit_bytes), (1, 4, 4));
    let error = store.set("b".into(), vec![2], None).await.unwrap_err();
    let failure = error.failure();
    assert_eq!(failure.code, 1304);
    let details: serde_json::Value =
        serde_json::from_str(failure.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["quota"],
        json!({"name": "store_bytes", "limit": 4, "used": 4})
    );
    assert_eq!(store.get("b".into()).await.unwrap(), None);
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// Opens and reopens an in-memory Store through UniFFI using real distribution tickets.
#[actix_web::test]
async fn should_reuse_native_memory_store_with_a_new_distribution_ticket() {
    let mut stack = NativeAccountStack::start().await;
    enable_store(&mut stack);
    let sdk = open_host(&mut stack, |builder| {
        builder
            .set_storage_backend(StorageBackendType::Memory)
            .unwrap();
    })
    .await;
    let store = bind(&sdk, &stack.app_ref).await.store().unwrap();
    store
        .set("cache".into(), vec![1, 2, 3], None)
        .await
        .unwrap();
    sdk.unbind_app(stack.app_ref.clone(), true).await.unwrap();
    let reopened = bind(&sdk, &stack.app_ref).await.store().unwrap();
    assert_eq!(
        reopened.get("cache".into()).await.unwrap(),
        Some(vec![1, 2, 3])
    );
    assert!(!stack
        .directory
        .path()
        .join("open-file-sdk")
        .join(&stack.app_ref)
        .join("app-kv.sqlite3")
        .exists());
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// Exercises uploads and signed reads through the native entry points and the real Open API.
#[actix_web::test]
async fn should_publish_direct_and_queued_uploads_through_the_bound_native_host() {
    let mut stack = NativeAccountStack::start().await;
    let sdk = open_host(&mut stack, |_| {}).await;
    let launch = sdk.prepare_launch(stack.app_ref.clone()).await.unwrap();
    let ticket = launch.ticket.unwrap();
    let session = sdk
        .bind_native_app(stack.app_ref.clone(), ticket.clone())
        .await
        .unwrap();
    let file = session.file().unwrap();
    session
        .auth()
        .unwrap()
        .authorize(vec![WRITE_SCOPE.to_owned()], AuthPrompt::Consent)
        .await
        .unwrap();

    let direct = file
        .upload_file("direct.txt".into(), MIME.into(), b"one".to_vec())
        .await
        .unwrap();
    assert!(PublicIdKind::File.decode(&direct).is_some());

    let queue = file.open_file_queue().await.unwrap();
    let task = queue
        .enqueue_upload("queued.txt".into(), MIME.into(), b"two".to_vec())
        .await
        .unwrap();
    let finished = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let task = queue.get_task(task.task_id.clone()).await.unwrap();
            match task.status {
                FileTransferStatus::Completed => break task,
                FileTransferStatus::Failed | FileTransferStatus::Cancelled => {
                    panic!(
                        "unexpected native upload state: {:?}, code {:?}",
                        task.status, task.failure_code
                    );
                }
                _ => tokio::time::sleep(Duration::from_millis(25)).await,
            }
        }
    })
    .await
    .expect("the native upload task must settle");
    let queued = finished.file_id.unwrap();
    assert_ne!(direct, queued);
    assert!(PublicIdKind::File.decode(&queued).is_some());
    assert_eq!(finished.transferred_bytes, 3);

    session
        .auth()
        .unwrap()
        .authorize(vec![READ_SCOPE.to_owned()], AuthPrompt::Consent)
        .await
        .unwrap();
    let metadata = file.file_metadata(direct.clone()).await.unwrap();
    assert_eq!(
        session.file_metadata(direct.clone()).await.unwrap(),
        metadata
    );
    assert_eq!(metadata.file_ref, direct);
    assert_eq!(metadata.filename, "direct.txt");
    assert_eq!(metadata.content_type, MIME);
    assert_eq!(metadata.size, 3);
    assert!(chrono::DateTime::parse_from_rfc3339(&metadata.created_at).is_ok());
    let destination = stack.directory.path().join("download.txt");
    let downloaded = file
        .download_file_to_path(direct.clone(), destination.to_string_lossy().into_owned())
        .await
        .unwrap();
    assert_eq!(metadata, downloaded);
    assert_eq!(std::fs::read(destination).unwrap(), b"one");

    sdk.close_launch_ticket(ticket, stack.app_ref.clone())
        .unwrap();
    assert!(matches!(session.file(), Err(err) if err.failure().code == 1302));
    assert_eq!(
        file.file_metadata(direct.clone())
            .await
            .unwrap_err()
            .failure()
            .code,
        1302
    );
    sdk.unbind_app(stack.app_ref.clone(), true).await.unwrap();
    assert!(queue.get_task(task.task_id.clone()).await.is_err());
    assert!(session.file_metadata(direct).await.is_err());
    let reopened = bind(&sdk, &stack.app_ref)
        .await
        .file()
        .unwrap()
        .open_file_queue()
        .await
        .unwrap();
    assert_eq!(
        reopened.get_task(task.task_id).await.unwrap().file_id,
        Some(queued)
    );

    let files = diesel::sql_query(
        "SELECT count(*) = 2 AND bool_and(scope = 'miniapp_user') AS ok
         FROM public.files WHERE tenant_id=$1",
    )
    .bind::<SqlUuid, _>(stack.tenant)
    .get_result::<Durable>(&mut stack.admin)
    .unwrap();
    assert!(
        files.ok,
        "both uploads must publish app-scoped file records"
    );
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// A launch for a different application must have its own file capability to open a handle.
#[actix_web::test]
async fn should_require_the_bound_launch_file_capability_for_native_file_client() {
    let mut stack = NativeAccountStack::start().await;
    let sdk = open_host(&mut stack, |_| {}).await;
    let permitted = bind(&sdk, &stack.app_ref).await;
    assert!(permitted.file().is_ok());

    let restricted_id = Uuid::now_v7();
    let restricted_ref = PublicIdKind::MiniApp.encode(restricted_id.as_u128());
    seed_manifest_release(
        &mut stack.admin,
        &stack.device,
        restricted_id,
        "stable",
        4804,
        "1.0.0",
    );
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET app_id=$1, capabilities='[]'::jsonb WHERE id=$2",
    )
    .bind::<Text, _>(&restricted_ref)
    .bind::<SqlUuid, _>(restricted_id)
    .execute(&mut stack.admin)
    .unwrap();
    let restricted = bind(&sdk, &restricted_ref).await;
    assert!(matches!(restricted.file(), Err(err) if err.failure().code == 3004));
    assert!(permitted.file().is_ok());

    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// An application grant cannot enable the file module disabled by the native host.
#[actix_web::test]
async fn should_reject_app_file_operations_when_only_non_file_native_modules_are_enabled() {
    let mut stack = NativeAccountStack::start().await;
    let sdk = open_host(&mut stack, |builder| {
        builder
            .set_modules(vec![SdkModule::Updates, SdkModule::Store])
            .unwrap();
    })
    .await;
    let session = bind(&sdk, &stack.app_ref).await;
    assert_eq!(session.readiness().unwrap().capabilities, ["file"]);
    assert!(matches!(session.file(), Err(err) if err.failure().code == 9012));
    assert_eq!(
        session
            .upload_file("denied.txt".into(), MIME.into(), b"denied".to_vec())
            .await
            .unwrap_err()
            .failure()
            .code,
        9012
    );
    let readiness: serde_json::Value =
        serde_json::from_str(&sdk.readiness_json().unwrap()).unwrap();
    let modules: Vec<String> = serde_json::from_value(readiness["modules"].clone()).unwrap();
    assert!(modules.iter().any(|module| module == "MPUpdate"));
    assert!(modules.iter().any(|module| module == "MPStore"));
    assert!(!modules.iter().any(|module| module == "MPFile"));

    sdk.shutdown().await.unwrap();
    stack.stop().await;
}
