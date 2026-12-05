//! Native application-scoped transfer against the serving API and signed object storage.

use super::{Durable, FixtureSigner, NativeAccountStack, CONTACT, PASSWORD};
use diesel::{connection::SimpleConnection, sql_types::Uuid as SqlUuid, RunQueryDsl};
use ed25519_dalek::{Signer, SigningKey};
use mp_kernel::ids::PublicIdKind;
use mp_sdk_ffi::{
    AppSession, AuthPrompt, ConsentCallback, ConsentDecision, ConsentPrompt, FileTransferStatus,
    MpConfig, MpSdk, MpSdkBuilder, NativeLoginIdKind, NativeOtpPurpose, PlatformConsentUi,
    PlatformDeviceSigner, SdkError,
};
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
async fn open_host(stack: &mut NativeAccountStack) -> Arc<MpSdk> {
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
             VALUES ('file_content_types', '[\"text/plain\"]');",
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
            virtual_file_prefix: None,
            im: None,
        },
        Arc::new(FixtureSigner(signer)),
    )
    .unwrap();
    builder.set_consent_ui(Arc::new(AllowFiles)).unwrap();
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

/// Exercises uploads and signed reads through the native entry points and the real Open API.
#[actix_web::test]
async fn should_publish_direct_and_queued_uploads_through_the_bound_native_host() {
    let mut stack = NativeAccountStack::start().await;
    let sdk = open_host(&mut stack).await;
    let session = bind(&sdk, &stack.app_ref).await;
    session
        .auth()
        .unwrap()
        .authorize(vec![WRITE_SCOPE.to_owned()], AuthPrompt::Consent)
        .await
        .unwrap();

    let direct = session
        .upload_file("direct.txt".into(), MIME.into(), b"one".to_vec())
        .await
        .unwrap();
    assert!(PublicIdKind::File.decode(&direct).is_some());

    let queue = session.open_file_queue().await.unwrap();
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
    let metadata = session.file_metadata(direct.clone()).await.unwrap();
    assert_eq!(metadata.file_ref, direct);
    assert_eq!(metadata.filename, "direct.txt");
    assert_eq!(metadata.content_type, MIME);
    assert_eq!(metadata.size, 3);
    assert!(chrono::DateTime::parse_from_rfc3339(&metadata.created_at).is_ok());
    let destination = stack.directory.path().join("download.txt");
    let downloaded = session
        .download_file_to_path(direct.clone(), destination.to_string_lossy().into_owned())
        .await
        .unwrap();
    assert_eq!(metadata, downloaded);
    assert_eq!(std::fs::read(destination).unwrap(), b"one");

    sdk.unbind_app(stack.app_ref.clone(), true).await.unwrap();
    assert!(queue.get_task(task.task_id.clone()).await.is_err());
    assert!(session.file_metadata(direct).await.is_err());
    let reopened = bind(&sdk, &stack.app_ref)
        .await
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
