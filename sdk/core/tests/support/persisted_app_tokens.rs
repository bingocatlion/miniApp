//! Contracts for refresh token durability against the signed SDK test issuer.

use super::*;
use mp_sdk_core::{credential_store::SecureCredentialStore, SdkResult};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use zeroize::Zeroizing;

#[derive(Default)]
struct TestStore {
    records: Mutex<HashMap<String, Vec<u8>>>,
    reject_delete: AtomicBool,
}

#[async_trait::async_trait]
impl SecureCredentialStore for TestStore {
    async fn get(&self, key: &str) -> SdkResult<Option<Zeroizing<Vec<u8>>>> {
        Ok(self
            .records
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .map(Zeroizing::new))
    }

    async fn put(&self, key: &str, value: &[u8]) -> SdkResult<()> {
        self.records
            .lock()
            .unwrap()
            .insert(key.into(), value.into());
        Ok(())
    }

    async fn delete(&self, key: &str) -> SdkResult<()> {
        if self.reject_delete.load(Ordering::Relaxed) {
            return Err(mp_sdk_core::SdkError::StorageError(
                "fixture refused deletion".into(),
            ));
        }
        self.records.lock().unwrap().remove(key);
        Ok(())
    }
}

impl TestStore {
    /// Asserts the durable record contains the refresh token alone.
    fn assert_saved(&self, refresh: &OpaqueToken, access: &OpaqueToken) {
        let records = self.records.lock().unwrap();
        assert_eq!(records.len(), 1);
        let value = String::from_utf8_lossy(records.values().next().unwrap());
        assert!(value.contains(refresh.expose()));
        assert!(!value.contains(access.expose()));
    }
}

#[tokio::test]
async fn should_restore_and_retire_the_persisted_refresh_before_sending_it() {
    // given
    let storage = Arc::new(TestStore::default());
    let mut fixture =
        AppBindingFixture::with_builder(|builder| builder.secure_credential_store(storage.clone()))
            .await;
    let restart = fixture.restart_config();
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let (access, refresh) = (
        token(TokenPrefix::AccessToken),
        token(TokenPrefix::RefreshToken),
    );
    let app = fixture.bind_launch(Some(&device), &["im"]).await;
    let provider = app
        .token_provider(&["im.session", "offline_access"])
        .unwrap();
    let ((), first) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &access, &refresh),
            provider.current()
        )
    })
    .await
    .unwrap();
    assert!(first.unwrap().access_token() == access.expose());
    storage.assert_saved(&refresh, &access);
    fixture.sdk.shutdown().await.unwrap();

    // when
    fixture.sdk = MpSdkBuilder::new(restart)
        .device("application-fixture", "ios", fixture.signer.clone())
        .secure_credential_store(storage.clone())
        .build()
        .await
        .unwrap();
    let next_device = token(TokenPrefix::DeviceSession);
    let app = fixture.bind_launch(Some(&next_device), &["im"]).await;
    let provider = app
        .token_provider(&["offline_access", "im.session"])
        .unwrap();
    let (next_access, next_refresh) = (
        token(TokenPrefix::AccessToken),
        token(TokenPrefix::RefreshToken),
    );
    let serve_refresh = async {
        let (mut stream, headers, body) = read_request(&fixture.server, "/oauth2/token").await;
        assert!(headers["authorization"] == format!("Device {}", next_device.expose()));
        let form: HashMap<_, _> = url::form_urlencoded::parse(&body).into_owned().collect();
        assert_eq!(form["grant_type"], "refresh_token");
        assert!(form["refresh_token"] == refresh.expose());
        assert!(
            storage.records.lock().unwrap().is_empty(),
            "remove the stored token before transmission"
        );
        grant(&mut stream, &next_access, &next_refresh).await;
    };
    let concurrent = futures::future::join_all((0..10).map(|_| provider.current()));
    let ((), restored) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(serve_refresh, concurrent)
    })
    .await
    .unwrap();

    // then
    assert!(restored
        .into_iter()
        .all(|result| result.unwrap().access_token() == next_access.expose()));
    storage.assert_saved(&next_refresh, &next_access);
    fixture.sdk.on_host_logout().await.unwrap();
    assert!(storage.records.lock().unwrap().is_empty());
}

#[tokio::test]
async fn should_require_durable_retirement_and_never_replay_an_uncertain_refresh() {
    // given
    let storage = Arc::new(TestStore::default());
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.secure_credential_store(storage.clone()))
            .await;
    let device = token(TokenPrefix::DeviceSession);
    let access = token(TokenPrefix::AccessToken);
    let refresh = token(TokenPrefix::RefreshToken);
    let app = fixture.bind_launch(Some(&device), &["im"]).await;
    let provider = app
        .token_provider(&["im.session", "offline_access"])
        .unwrap();
    let ((), first) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &access, &refresh),
            provider.current()
        )
    })
    .await
    .unwrap();

    // when storage refuses to retire the refresh
    storage.reject_delete.store(true, Ordering::Relaxed);
    let error = provider.refresh_expired(&first.unwrap()).await.unwrap_err();

    // then the credential was never sent
    assert!(matches!(
        error,
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::StorageError(_),
            ..
        }
    ));
    storage.assert_saved(&refresh, &access);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), fixture.server.accept())
            .await
            .is_err()
    );
    storage.reject_delete.store(false, Ordering::Relaxed);

    // when the issuer receives the retired token but the result is uncertain
    let deny = async {
        let (mut stream, _, body) = read_request(&fixture.server, "/oauth2/token").await;
        let form: HashMap<_, _> = url::form_urlencoded::parse(&body).into_owned().collect();
        assert_eq!(form["grant_type"], "refresh_token");
        assert!(form["refresh_token"] == refresh.expose());
        assert!(storage.records.lock().unwrap().is_empty());
        reply(&mut stream, "503 Service Unavailable", json!({"code":1003})).await;
    };
    let ((), ambiguous) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(deny, provider.current())
    })
    .await
    .unwrap();
    assert_eq!(ambiguous.unwrap_err().error_code(), 1003);

    // then acquiring again uses a new authorization, never the old refresh
    let new_access = token(TokenPrefix::AccessToken);
    let new_refresh = token(TokenPrefix::RefreshToken);
    let ((), fresh) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &new_access, &new_refresh),
            provider.current()
        )
    })
    .await
    .unwrap();
    assert!(fresh.unwrap().access_token() == new_access.expose());
    storage.assert_saved(&new_refresh, &new_access);
}

#[tokio::test]
async fn should_delete_only_the_unbound_app_credentials_when_keeping_application_data() {
    // given
    let storage = Arc::new(TestStore::default());
    let mut fixture =
        AppBindingFixture::with_builder(|builder| builder.secure_credential_store(storage.clone()))
            .await;
    let device = token(TokenPrefix::DeviceSession);
    let first_app_id = fixture.app_id.clone();
    let first = fixture.bind_launch(Some(&device), &["im"]).await;
    let first_provider = first
        .token_provider(&["im.session", "offline_access"])
        .unwrap();
    let (first_access, first_refresh) = (
        token(TokenPrefix::AccessToken),
        token(TokenPrefix::RefreshToken),
    );
    let (_, first_grant) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &first_access, &first_refresh),
            first_provider.current()
        )
    })
    .await
    .unwrap();
    first_grant.unwrap();
    fixture.app_id = PublicIdKind::MiniApp.encode(777);
    let second = fixture.bind_launch(None, &["im"]).await;
    let second_provider = second
        .token_provider(&["im.session", "offline_access"])
        .unwrap();
    let (second_access, second_refresh) = (
        token(TokenPrefix::AccessToken),
        token(TokenPrefix::RefreshToken),
    );
    let (_, second_grant) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &second_access, &second_refresh),
            second_provider.current()
        )
    })
    .await
    .unwrap();
    let second_grant = second_grant.unwrap();

    // when
    fixture.sdk.unbind_app(&first_app_id, true).await.unwrap();

    // then
    assert_eq!(
        first_provider.current().await.unwrap_err().error_code(),
        9010
    );
    assert!(Arc::ptr_eq(
        &second_provider.current().await.unwrap(),
        &second_grant
    ));
    storage.assert_saved(&second_refresh, &second_access);
    let records = storage.records.lock().unwrap();
    let value = String::from_utf8_lossy(records.values().next().unwrap());
    assert!(!value.contains(first_refresh.expose()));
}

/// Verifies a concurrent refresh is retired with its app and another app keeps both grants.
#[tokio::test]
async fn should_clear_only_the_revoked_apps_cached_and_durable_tokens() {
    let storage = Arc::new(TestStore::default());
    let mut fixture =
        AppBindingFixture::with_builder(|builder| builder.secure_credential_store(storage.clone()))
            .await;
    let device = token(TokenPrefix::DeviceSession);
    let first = fixture.bind_launch(Some(&device), &["im"]).await;
    let scopes = ["im.session", "offline_access"];
    let first_provider = first.token_provider(&scopes).unwrap();
    let (first_access, first_refresh) = (
        token(TokenPrefix::AccessToken),
        token(TokenPrefix::RefreshToken),
    );
    let (_, issued) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &first_access, &first_refresh),
            first_provider.current()
        )
    })
    .await
    .unwrap();
    issued.unwrap();
    fixture.app_id = PublicIdKind::MiniApp.encode(777);
    let second = fixture.bind_launch(None, &["im"]).await;
    let second_provider = second.token_provider(&scopes).unwrap();
    let (second_access, second_refresh) = (
        token(TokenPrefix::AccessToken),
        token(TokenPrefix::RefreshToken),
    );
    let (_, second_grant) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &second_access, &second_refresh),
            second_provider.current()
        )
    })
    .await
    .unwrap();
    let second_grant = second_grant.unwrap();
    let id = uuid::Uuid::now_v7();
    let openid_access = token(TokenPrefix::AccessToken);
    let rotated_access = token(TokenPrefix::AccessToken);
    let rotated_refresh = token(TokenPrefix::RefreshToken);
    let (rotation_sent, during_rotation) = tokio::sync::oneshot::channel();
    let issuer = async {
        serve_openid(&fixture, first.namespace().app_id(), &openid_access).await;
        serve_revocation(
            &fixture,
            id,
            &openid_access,
            "503 Service Unavailable",
            json!({"code":1003}),
        )
        .await;
        let (mut stream, _, bytes) = read_request(&fixture.server, "/oauth2/token").await;
        let form: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
        assert_eq!(form["grant_type"], "refresh_token");
        assert!(form["refresh_token"] == first_refresh.expose());
        rotation_sent.send(()).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), fixture.server.accept())
                .await
                .is_err(),
            "revocation waits until an earlier refresh has been published"
        );
        grant(&mut stream, &rotated_access, &rotated_refresh).await;
        serve_revocation(
            &fixture,
            id,
            &openid_access,
            "200 OK",
            json!({"code":0,"data":{}}),
        )
        .await;
    };
    let client = async {
        assert_eq!(
            first
                .revoke_authorization(id)
                .await
                .unwrap_err()
                .error_code(),
            1003
        );
        let active = first_provider.current().await.unwrap();
        assert!(active.access_token() == first_access.expose());
        assert!(storage_contains(&storage, &first_refresh));
        let during_refresh = async {
            during_rotation.await.unwrap();
            first.revoke_authorization(id).await
        };
        let (renewed, retired) =
            tokio::join!(first_provider.refresh_expired(&active), during_refresh);
        assert!(renewed.unwrap().access_token() == rotated_access.expose());
        retired.unwrap();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(issuer, client);
    })
    .await
    .unwrap();
    assert!(!storage_contains(&storage, &first_refresh));
    assert!(!storage_contains(&storage, &rotated_refresh));
    assert_eq!(
        first_provider.current().await.unwrap_err().error_code(),
        9010
    );
    assert!(first.token_provider(&scopes).is_ok());
    assert!(Arc::ptr_eq(
        &second_provider.current().await.unwrap(),
        &second_grant
    ));
    storage.assert_saved(&second_refresh, &second_access);
}

/// Verifies a failed local deletion prevents an old refresh from reaching the issuer.
#[tokio::test]
async fn should_retry_protected_cleanup_before_using_a_revoked_apps_credentials() {
    let storage = Arc::new(TestStore::default());
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.secure_credential_store(storage.clone()))
            .await;
    let device = token(TokenPrefix::DeviceSession);
    let app = fixture.bind_launch(Some(&device), &["im"]).await;
    let scopes = ["im.session", "offline_access"];
    let old_provider = app.token_provider(&scopes).unwrap();
    let old_access = token(TokenPrefix::AccessToken);
    let old_refresh = token(TokenPrefix::RefreshToken);
    let ((), issued) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &old_access, &old_refresh),
            old_provider.current()
        )
    })
    .await
    .unwrap();
    issued.unwrap();

    storage.reject_delete.store(true, Ordering::Relaxed);
    let id = uuid::Uuid::now_v7();
    let bearer = token(TokenPrefix::AccessToken);
    let issuer = async {
        serve_openid(&fixture, &fixture.app_id, &bearer).await;
        serve_revocation(&fixture, id, &bearer, "200 OK", json!({"code":0,"data":{}})).await;
    };
    let ((), result) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(issuer, app.revoke_authorization(id))
    })
    .await
    .unwrap();
    assert!(matches!(
        result,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::StorageError(_),
            ..
        })
    ));
    assert!(storage_contains(&storage, &old_refresh));
    let new_provider = app.token_provider(&scopes).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(1), new_provider.current())
        .await
        .unwrap();
    assert!(matches!(
        result,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::StorageError(_),
            ..
        })
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), fixture.server.accept())
            .await
            .is_err()
    );

    storage.reject_delete.store(false, Ordering::Relaxed);
    let new_access = token(TokenPrefix::AccessToken);
    let new_refresh = token(TokenPrefix::RefreshToken);
    let ((), issued) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            serve_initial(&fixture, &new_access, &new_refresh),
            new_provider.current()
        )
    })
    .await
    .unwrap();
    assert!(issued.unwrap().access_token() == new_access.expose());
    assert!(!storage_contains(&storage, &old_refresh));
    storage.assert_saved(&new_refresh, &new_access);
}

/// Finds a protected refresh in this test's vault without printing credential material.
fn storage_contains(storage: &TestStore, refresh: &OpaqueToken) -> bool {
    storage
        .records
        .lock()
        .unwrap()
        .values()
        .any(|bytes| String::from_utf8_lossy(bytes).contains(refresh.expose()))
}

/// Serves one application-specific OpenID authorization and SDK access exchange.
async fn serve_openid(fixture: &AppBindingFixture, app_id: &str, access: &OpaqueToken) {
    let (mut stream, _, bytes) = read_request(&fixture.server, "/oauth2/authorize").await;
    let request: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(request["client_id"], format!("{app_id}.sdk"));
    assert_eq!(request["scope"], "openid");
    let code = token(TokenPrefix::AuthorizationCode);
    reply(
        &mut stream,
        "200 OK",
        json!({"code":0,"data":{
            "status":"code", "code":code.expose(), "expires_in":60
        }}),
    )
    .await;
    let (mut stream, _, _) = read_request(&fixture.server, "/oauth2/token").await;
    reply(
        &mut stream,
        "200 OK",
        json!({
            "access_token":access.expose(),"token_type":"Bearer","scope":"openid","expires_in":900
        }),
    )
    .await;
}

/// Requires an app-scoped DELETE with the SDK's OpenID bearer.
async fn serve_revocation(
    fixture: &AppBindingFixture,
    id: uuid::Uuid,
    access: &OpaqueToken,
    status: &str,
    response: Value,
) {
    let (mut stream, headers, body) = signed_host::read_request_with_method(
        &fixture.server,
        "DELETE",
        &format!("/v1/open/authorizations/{id}?view=app"),
    )
    .await;
    assert_eq!(headers["x-sdk-version"], env!("CARGO_PKG_VERSION"));
    assert!(headers["authorization"] == format!("Bearer {}", access.expose()));
    assert!(body.is_empty());
    reply(&mut stream, status, response).await;
}

fn token(prefix: TokenPrefix) -> OpaqueToken {
    OpaqueToken::generate(prefix).unwrap()
}

async fn serve_initial(fixture: &AppBindingFixture, access: &OpaqueToken, refresh: &OpaqueToken) {
    let (mut stream, _, _) = read_request(&fixture.server, "/oauth2/authorize").await;
    let code = token(TokenPrefix::AuthorizationCode);
    reply(
        &mut stream,
        "200 OK",
        json!({"code":0,"data":{
            "status":"code", "code":code.expose(), "expires_in":60
        }}),
    )
    .await;
    let (mut stream, _, body) = read_request(&fixture.server, "/oauth2/token").await;
    let form: HashMap<_, _> = url::form_urlencoded::parse(&body).into_owned().collect();
    assert_eq!(form["grant_type"], "authorization_code");
    assert!(form["code"] == code.expose());
    grant(&mut stream, access, refresh).await;
}

async fn grant(
    stream: &mut tokio::io::BufReader<tokio::net::TcpStream>,
    access: &OpaqueToken,
    refresh: &OpaqueToken,
) {
    reply(
        stream,
        "200 OK",
        json!({
            "access_token": access.expose(), "refresh_token": refresh.expose(),
            "token_type":"Bearer", "scope":"im.session offline_access", "expires_in":900,
        }),
    )
    .await;
}
