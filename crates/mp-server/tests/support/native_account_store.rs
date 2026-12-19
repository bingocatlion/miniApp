//! Two independently authenticated SDK devices sharing an application Store.

use super::{FixtureSigner, NativeAccountStack, CONTACT, PASSWORD};
use diesel::{sql_types::Bool, QueryableByName, RunQueryDsl};
use ed25519_dalek::SigningKey;
use mp_sdk_core::{
    app_session::{AppSession, BindOptions},
    developer_auth::{ConsentDecision, ConsentPrompt, ConsentUi, Prompt},
    native_account::{NativeLoginIdKind, NativeLoginProof, NativeOtpPurpose},
    HostIdentity, MpConfig, MpSdk, MpSdkBuilder, SdkResult,
};
use std::sync::Arc;

const SCOPE: &str = "store.sync";

struct AllowStore;

#[async_trait::async_trait]
impl ConsentUi for AllowStore {
    /// Approves only the Store scope presented by this fixture.
    async fn decide(&self, prompt: ConsentPrompt) -> SdkResult<ConsentDecision> {
        let granted_scopes: Vec<_> = prompt.scopes.into_iter().map(|scope| scope.scope).collect();
        assert_eq!(granted_scopes, [SCOPE]);
        Ok(ConsentDecision::Approve { granted_scopes })
    }
}

/// Builds a host with an independent local database and Ed25519 device key.
async fn host(stack: &NativeAccountStack, name: &str, seed: u8) -> Arc<MpSdk> {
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
    .consent_ui(Arc::new(AllowStore))
    .build()
    .await
    .unwrap()
}

/// Uses the real distribution service to issue and consume a Store-enabled ticket.
async fn bind(sdk: &Arc<MpSdk>, app: &str) -> AppSession {
    let launch = sdk.prepare_launch(app).await.unwrap();
    sdk.bind_app(
        app,
        BindOptions {
            launch_ticket: &launch.ticket.expect("Store launch ticket"),
            host_user_token: None,
        },
    )
    .await
    .unwrap()
}

#[derive(QueryableByName)]
struct StoreReceipt {
    #[diesel(sql_type = Bool)]
    tombstone: bool,
}

/// Verifies cross-device writes, conflict copies, reconciliation and durable deletion.
#[actix_web::test]
async fn should_sync_store_between_two_live_native_devices() {
    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"file\",\"store\"]',
             approved_scopes=ARRAY['openid','store.sync'] WHERE app_id=$1",
    )
    .bind::<diesel::sql_types::Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();
    diesel::sql_query(
        "INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id)
         SELECT tenant_id, id, 'production', app_id FROM mp_miniapp.miniapp WHERE app_id=$1",
    )
    .bind::<diesel::sql_types::Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();

    let first = host(&stack, "cloud-store-device-a", 0x42).await;
    let second = host(&stack, "cloud-store-device-b", 0x43).await;
    let native = first.native_account().unwrap();
    native
        .request_code(CONTACT, NativeOtpPurpose::Register)
        .await
        .unwrap();
    let code = stack.next_code().await;
    let user = native
        .register(CONTACT, NativeLoginIdKind::Email, PASSWORD, &code)
        .await
        .unwrap();
    assert_eq!(
        second
            .native_account()
            .unwrap()
            .login(CONTACT, NativeLoginProof::Password(PASSWORD))
            .await
            .unwrap(),
        user,
    );

    let first_session = bind(&first, &stack.app_ref).await;
    let second_session = bind(&second, &stack.app_ref).await;
    assert_eq!(first_session.user_ref().unwrap(), user);
    assert_eq!(second_session.user_ref().unwrap(), user);
    first_session
        .authorize(&[SCOPE], Prompt::Consent)
        .await
        .expect("the issuer must persist the user's Store consent");

    let a = first_session.store().unwrap();
    let b = second_session.store().unwrap();
    let draft = vec![0, 255, 42];
    a.set("draft", draft.clone(), Some(600)).await.unwrap();
    assert_eq!(b.get("draft").await.unwrap(), None);
    assert_eq!(
        a.sync()
            .await
            .expect("device A pushes to the Open API")
            .pushed,
        1
    );
    assert_eq!(b.sync().await.unwrap().pulled, 1);
    assert_eq!(b.get("draft").await.unwrap(), Some(draft));

    let changed_on_a = b"device A update".to_vec();
    let changed_on_b = b"device B conflict".to_vec();
    a.set("draft", changed_on_a.clone(), None).await.unwrap();
    b.set("draft", changed_on_b.clone(), None).await.unwrap();
    assert_eq!(a.sync().await.unwrap().pushed, 1);
    let result = b.sync().await.unwrap();
    assert_eq!((result.pushed, result.conflicts), (1, 1));
    assert_eq!(
        b.get("__conflict::draft").await.unwrap(),
        Some(changed_on_a)
    );
    assert_eq!(a.sync().await.unwrap().pulled, 1);
    assert_eq!(a.get("draft").await.unwrap(), Some(changed_on_b));

    b.delete("draft").await.unwrap();
    assert_eq!(b.sync().await.unwrap().pushed, 1);
    assert_eq!(a.sync().await.unwrap().pulled, 1);
    assert_eq!(a.get("draft").await.unwrap(), None);

    let receipt = diesel::sql_query(
        "SELECT count(*) = 1 AND bool_and(deleted) AS tombstone
         FROM mp_file.store_kv WHERE tenant_id=$1 AND key='draft'",
    )
    .bind::<diesel::sql_types::Uuid, _>(stack.tenant)
    .get_result::<StoreReceipt>(&mut stack.admin)
    .unwrap();
    assert!(
        receipt.tombstone,
        "the serving database must retain the deletion"
    );
    first.shutdown().await.unwrap();
    second.shutdown().await.unwrap();
    stack.stop().await;
}
