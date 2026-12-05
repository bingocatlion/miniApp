//! Native Dimina mapping contract through an authorized platform application session.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use diesel::{sql_types::Text, RunQueryDsl};
use ed25519_dalek::SigningKey;
use mp_kernel::ids::PublicIdKind;
use mp_sdk_ffi::{
    MpConfig, MpSdkBuilder, NativeLoginIdKind, NativeOtpPurpose, SdkError, VirtualPathResolver,
};
use uuid::Uuid;

use super::{seed_manifest_release, FixtureSigner, NativeAccountStack, CONTACT, PASSWORD};

const PREFIX: &str = "fixture+media://";

struct Resolver {
    parent: PathBuf,
    calls: AtomicUsize,
}

impl VirtualPathResolver for Resolver {
    /// Uses one application subdirectory for the existing Dimina fixture files.
    fn sandbox_root(&self, app_id: String) -> Result<String, SdkError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(self.parent.join(app_id).display().to_string())
    }

    /// Maps selected fixture routes, including a stale and a deliberately misrouted path.
    fn resolve(&self, app_id: String, virtual_path: String) -> Result<String, SdkError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let relative = virtual_path.strip_prefix(PREFIX).unwrap();
        if relative == "tmp/misrouted.png" {
            return Ok(self.parent.join("not-owned.png").display().to_string());
        }
        let file = self.parent.join(app_id).join(relative.replace("%20", " "));
        Ok(file.display().to_string())
    }

    /// Returns a round-trippable route except for the deliberately mislabelled file.
    fn to_virtual(&self, app_id: String, real_path: String) -> Result<String, SdkError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let root = self.parent.join(app_id).canonicalize().unwrap();
        let file = Path::new(&real_path).strip_prefix(root).unwrap();
        if file == Path::new("tmp/mislabeled.png") {
            return Ok(format!("{PREFIX}tmp/hello%20world.png"));
        }
        Ok(format!(
            "{PREFIX}{}",
            file.display().to_string().replace(' ', "%20")
        ))
    }
}

/// Checks that the admitted native session translates only existing, owned files in either direction.
#[actix_web::test]
async fn should_resolve_existing_virtual_files_only_for_the_bound_application() {
    let mut stack = NativeAccountStack::start().await;
    let resolver = Arc::new(Resolver {
        parent: stack.directory.path().join("dimina"),
        calls: AtomicUsize::new(0),
    });
    let local = resolver.parent.join(&stack.app_ref).join("tmp");
    let photo = local.join("hello world.png");
    let wrong = local.join("mislabeled.png");
    let outside = resolver.parent.join("not-owned.png");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(&photo, b"application photo").unwrap();
    std::fs::write(&wrong, b"different application photo").unwrap();
    std::fs::write(&outside, b"outside").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, local.join("link.png")).unwrap();

    let signer = SigningKey::from_bytes(&[0x69; 32]);
    let builder = MpSdkBuilder::for_native_account(
        MpConfig {
            host_key: stack.credential.host_key.clone(),
            host_secret: stack.credential.secret.as_str().into(),
            base_url: stack.origin.clone(),
            auth_issuer: Some(stack.auth_origin.clone()),
            storage_root: stack
                .directory
                .path()
                .join("path-sdk")
                .display()
                .to_string(),
            device_id: "native-path-device".into(),
            platform: "ios".into(),
            device_public_key: signer.verifying_key().to_bytes().to_vec(),
            virtual_file_prefix: Some(PREFIX.into()),
            im: None,
        },
        Arc::new(FixtureSigner(signer)),
    )
    .unwrap();
    builder.set_path_resolver(resolver.clone()).unwrap();
    let sdk = builder.build().await.unwrap();
    assert!(matches!(
        builder.set_path_resolver(resolver.clone()),
        Err(SdkError::AlreadyExists { .. })
    ));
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
    let launch = sdk.prepare_launch(stack.app_ref.clone()).await.unwrap();
    let app = sdk
        .bind_native_app(stack.app_ref.clone(), launch.ticket.unwrap())
        .await
        .unwrap();

    let other = PublicIdKind::MiniApp.encode(1234);
    for path in [
        "/tmp/a.png".to_string(),
        "difile://tmp/a.png".to_string(),
        format!("{PREFIX}tmp/%2e%2e/a.png"),
        format!("{PREFIX}tmp/{other}/a.png"),
    ] {
        assert_eq!(
            app.resolve_virtual_path(path)
                .await
                .unwrap_err()
                .failure()
                .code,
            1103
        );
    }
    assert_eq!(resolver.calls.load(Ordering::Relaxed), 0);
    let uri = format!("{PREFIX}tmp/hello%20world.png");
    let mapped = app.resolve_virtual_path(uri.clone()).await.unwrap();
    assert_eq!(mapped, photo.canonicalize().unwrap().display().to_string());
    assert_eq!(app.to_virtual_path(mapped).await.unwrap(), uri);
    assert_eq!(
        app.resolve_virtual_path(format!("{PREFIX}tmp/missing.png"))
            .await
            .unwrap_err()
            .failure()
            .code,
        1601
    );
    assert_eq!(
        app.resolve_virtual_path(format!("{PREFIX}tmp/misrouted.png"))
            .await
            .unwrap_err()
            .failure()
            .code,
        1103
    );
    #[cfg(unix)]
    assert_eq!(
        app.resolve_virtual_path(format!("{PREFIX}tmp/link.png"))
            .await
            .unwrap_err()
            .failure()
            .code,
        1103
    );
    assert_eq!(
        app.to_virtual_path(outside.display().to_string())
            .await
            .unwrap_err()
            .failure()
            .code,
        1103
    );
    assert_eq!(
        app.to_virtual_path(wrong.display().to_string())
            .await
            .unwrap_err()
            .failure()
            .code,
        1103
    );

    let restricted_id = Uuid::now_v7();
    let restricted_ref = PublicIdKind::MiniApp.encode(restricted_id.as_u128());
    seed_manifest_release(
        &mut stack.admin,
        &stack.device,
        restricted_id,
        "stable",
        4801,
        "1.0.0",
    );
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[]'::jsonb, app_id=$1 WHERE id=$2",
    )
    .bind::<Text, _>(&restricted_ref)
    .bind::<diesel::sql_types::Uuid, _>(restricted_id)
    .execute(&mut stack.admin)
    .unwrap();
    let restricted_launch = sdk.prepare_launch(restricted_ref.clone()).await.unwrap();
    let restricted = sdk
        .bind_native_app(restricted_ref, restricted_launch.ticket.unwrap())
        .await
        .unwrap();
    let calls = resolver.calls.load(Ordering::Relaxed);
    assert_eq!(
        restricted
            .resolve_virtual_path(uri.clone())
            .await
            .unwrap_err()
            .failure()
            .code,
        3004
    );
    assert_eq!(resolver.calls.load(Ordering::Relaxed), calls);

    sdk.unbind_app(stack.app_ref.clone(), true).await.unwrap();
    assert_eq!(
        app.resolve_virtual_path(uri)
            .await
            .unwrap_err()
            .failure()
            .code,
        9010
    );
    assert_eq!(resolver.calls.load(Ordering::Relaxed), calls);
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}
