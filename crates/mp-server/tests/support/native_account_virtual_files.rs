//! Native Dimina mapping contract through an authorized platform application session.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
};

use diesel::{sql_types::Text, RunQueryDsl};
use ed25519_dalek::SigningKey;
use mp_kernel::ids::PublicIdKind;
use mp_sdk_ffi::{
    AppSession, BridgeCallError, CompressImageOptions, MediaImageFormat, MpConfig, MpSdk,
    MpSdkBuilder, NativeLoginIdKind, NativeOtpPurpose, PlatformMediaProcessor, SdkError,
    VirtualPathResolver,
};
use serde_json::{json, Value};
use uuid::Uuid;

use super::{seed_manifest_release, FixtureSigner, NativeAccountStack, CONTACT, PASSWORD};

pub(super) const PREFIX: &str = "fixture+media://";

pub(super) struct Resolver {
    pub(super) parent: PathBuf,
    calls: AtomicUsize,
    misroute_output: AtomicBool,
}

impl Resolver {
    /// Creates a fixture for the Dimina files of one platform host.
    pub(super) fn new(stack: &NativeAccountStack) -> Arc<Self> {
        Arc::new(Self {
            parent: stack.directory.path().join("dimina"),
            calls: AtomicUsize::new(0),
            misroute_output: AtomicBool::new(false),
        })
    }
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
        if self.misroute_output.load(Ordering::Relaxed) {
            return Ok(format!("{PREFIX}usr/input.png"));
        }
        Ok(format!(
            "{PREFIX}{}",
            file.display().to_string().replace(' ', "%20")
        ))
    }
}

/// Starts a signed native host and admits its app through the real platform launch.
pub(super) async fn open_host(
    stack: &mut NativeAccountStack,
    resolver: Arc<Resolver>,
    processor: Option<Arc<dyn PlatformMediaProcessor>>,
) -> (Arc<MpSdk>, Arc<AppSession>) {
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
    if let Some(processor) = processor {
        builder.set_media_processor(processor).unwrap();
    }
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
    (sdk, app)
}

/// Checks that the admitted native session translates only existing, owned files in either direction.
#[actix_web::test]
async fn should_resolve_existing_virtual_files_only_for_the_bound_application() {
    let mut stack = NativeAccountStack::start().await;
    let resolver = Resolver::new(&stack);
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

    let (sdk, app) = open_host(&mut stack, resolver.clone(), None).await;
    assert!(matches!(app.media(), Err(error) if error.failure().code == 3004));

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
        1600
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

/// Reads application-specific readiness and denies a snapshot after the ticket closes.
#[actix_web::test]
async fn should_report_typed_native_readiness_for_each_approved_launch() {
    use mp_sdk_ffi::{
        ReadinessAccount, ReadinessConnection, ReadinessFoundation, ReadinessIm, ReadinessStore,
    };

    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"store\"]'::jsonb WHERE app_id=$1",
    )
    .bind::<Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();
    let resolver = Resolver::new(&stack);
    let (sdk, app) = open_host(&mut stack, resolver, None).await;
    let host = sdk.readiness();
    assert_eq!(host.foundation, ReadinessFoundation::Ready);
    assert_eq!(host.account, ReadinessAccount::Authenticated);
    assert!(host.capabilities.is_empty());

    let first = app.readiness().unwrap();
    assert_eq!(first.account, ReadinessAccount::Authenticated);
    assert_eq!(first.connection, ReadinessConnection::Offline);
    assert_eq!(first.im, ReadinessIm::Disabled);
    assert_eq!(first.store, ReadinessStore::Ready);
    assert_eq!(first.capabilities, ["store"]);

    let second_id = Uuid::now_v7();
    let second_ref = PublicIdKind::MiniApp.encode(second_id.as_u128());
    seed_manifest_release(
        &mut stack.admin,
        &stack.device,
        second_id,
        "stable",
        4803,
        "1.0.0",
    );
    diesel::sql_query("UPDATE mp_miniapp.miniapp SET app_id=$1 WHERE id=$2")
        .bind::<Text, _>(&second_ref)
        .bind::<diesel::sql_types::Uuid, _>(second_id)
        .execute(&mut stack.admin)
        .unwrap();
    let launch = sdk.prepare_launch(second_ref.clone()).await.unwrap();
    let ticket = launch.ticket.unwrap();
    let second = sdk
        .bind_native_app(second_ref.clone(), ticket.clone())
        .await
        .unwrap();
    let snapshot = second.readiness().unwrap();
    assert_eq!(snapshot.capabilities, ["file"]);
    assert_eq!(snapshot.store, ReadinessStore::Disabled);

    sdk.close_launch_ticket(ticket, second_ref).unwrap();
    assert_eq!(second.readiness().unwrap_err().failure().code, 1302);
    assert_eq!(app.readiness().unwrap(), first);

    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// Checks animation access against the signed launch and rejects a retained manager after closure.
#[actix_web::test]
async fn should_scope_native_animation_to_the_approved_launch() {
    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"media\",\"animation\"]'::jsonb WHERE app_id=$1",
    )
    .bind::<Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();
    let resolver = Resolver::new(&stack);
    let (sdk, _) = open_host(&mut stack, resolver, None).await;
    let restricted_id = Uuid::now_v7();
    let restricted_ref = PublicIdKind::MiniApp.encode(restricted_id.as_u128());
    seed_manifest_release(
        &mut stack.admin,
        &stack.device,
        restricted_id,
        "stable",
        4802,
        "1.0.0",
    );
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"media\"]'::jsonb, app_id=$1 WHERE id=$2",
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
    assert!(matches!(
        restricted.media().unwrap().animation(),
        Err(error) if error.failure().code == 3004
    ));

    let launch = sdk.prepare_launch(stack.app_ref.clone()).await.unwrap();
    let ticket = launch.ticket.unwrap();
    let app = sdk
        .bind_native_app(stack.app_ref.clone(), ticket.clone())
        .await
        .unwrap();
    let media = app.media().unwrap();
    let animation = media.animation().unwrap();
    let lottie = br#"{"v":"5.7.0","w":4,"h":2,"fr":30,"ip":0,"op":3,"layers":[]}"#;
    let metadata: Value = serde_json::from_str(
        &animation
            .load_animation_json(lottie.to_vec(), None)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(metadata["format"], "lottie_json");
    assert_eq!(metadata["frame_count"], 3);
    sdk.close_launch_ticket(ticket, stack.app_ref.clone())
        .unwrap();
    assert_eq!(
        animation.cache_stats_json().unwrap_err().failure().code,
        1302
    );
    assert!(matches!(media.animation(), Err(error) if error.failure().code == 1302));

    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// Verifies actual image codecs, bounds, rollback and revocation under the signed media capability.
#[actix_web::test]
async fn should_compress_images_in_the_bound_application_sandbox() {
    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp SET capabilities='[\"media\"]'::jsonb WHERE app_id=$1",
    )
    .bind::<Text, _>(&stack.app_ref)
    .execute(&mut stack.admin)
    .unwrap();
    let resolver = Resolver::new(&stack);
    let root = resolver.parent.join(&stack.app_ref);
    let local = root.join("usr");
    std::fs::create_dir_all(&local).unwrap();
    let source = local.join("input.png");
    image::RgbaImage::from_fn(80, 40, |x, y| image::Rgba([x as u8, y as u8, 19, 113]))
        .save(&source)
        .unwrap();
    let original = std::fs::read(&source).unwrap();
    std::fs::write(local.join("invalid.png"), &original[..20]).unwrap();
    let oversized = std::fs::File::create(local.join("huge.png")).unwrap();
    oversized.set_len(32 * 1024 * 1024 + 1).unwrap();
    let (sdk, app) = open_host(&mut stack, resolver.clone(), None).await;
    let media = app.media().unwrap();
    let request = |format| CompressImageOptions {
        path: format!("{PREFIX}usr/input.png"),
        quality: 0.65,
        max_width: Some(20),
        max_height: Some(30),
        format,
    };
    assert_eq!(
        media
            .compress_image(CompressImageOptions {
                quality: f64::NAN,
                ..request(None)
            })
            .await
            .unwrap_err()
            .failure()
            .code,
        1001
    );
    assert!(!root.join("tmp").exists());
    for (format, codec, suffix) in [
        (None, image::ImageFormat::Png, ".png"),
        (
            Some(MediaImageFormat::Jpeg),
            image::ImageFormat::Jpeg,
            ".jpg",
        ),
        (
            Some(MediaImageFormat::Webp),
            image::ImageFormat::WebP,
            ".webp",
        ),
    ] {
        let output = media.compress_image(request(format)).await.unwrap();
        assert_eq!((output.width, output.height), (20, 10));
        assert!(output.path.starts_with(&format!("{PREFIX}tmp/mp-image-")));
        assert!(output.path.ends_with(suffix));
        let resolved = app.resolve_virtual_path(output.path).await.unwrap();
        let bytes = std::fs::read(resolved).unwrap();
        assert_eq!(output.size, bytes.len() as u64);
        assert_eq!(image::guess_format(&bytes).unwrap(), codec);
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (20, 10));
        if codec != image::ImageFormat::Jpeg {
            assert_eq!(decoded.get_pixel(10, 5).0[3], 113);
        }
    }
    assert_eq!(std::fs::read(&source).unwrap(), original);
    for (relative, code) in [
        ("usr/invalid.png", 1001),
        ("usr/huge.png", 1304),
        ("usr/%2e%2e/input.png", 1103),
    ] {
        let failure = media
            .compress_image(CompressImageOptions {
                path: format!("{PREFIX}{relative}"),
                ..request(None)
            })
            .await
            .unwrap_err();
        assert_eq!(failure.failure().code, code);
    }

    resolver.misroute_output.store(true, Ordering::Relaxed);
    assert_eq!(
        media
            .compress_image(request(None))
            .await
            .unwrap_err()
            .failure()
            .code,
        1103
    );
    assert_eq!(std::fs::read_dir(root.join("tmp")).unwrap().count(), 3);

    sdk.unbind_app(stack.app_ref.clone(), true).await.unwrap();
    assert_eq!(
        media
            .compress_image(request(None))
            .await
            .unwrap_err()
            .failure()
            .code,
        9010
    );
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}

/// Calls the public native bridge using the same flattened frame as the mini-program SDK.
async fn invoke_image(
    sdk: &MpSdk,
    app: &str,
    ticket: &str,
    mut args: Value,
) -> Result<Value, Value> {
    args["__mp"] = json!({
        "appId": app,
        "ticket": ticket,
        "v": 1,
        "rid": "0193fc00-0000-7000-8000-000000000001",
    });
    match sdk
        .bridge_invoke_with_details(
            "MPMedia".into(),
            "MPMedia.compressImage".into(),
            args.to_string(),
            Some(app.into()),
        )
        .await
    {
        Ok(value) => Ok(serde_json::from_str(&value).unwrap()),
        Err(BridgeCallError::Rejected { failure_json }) => {
            Err(serde_json::from_str(&failure_json).unwrap())
        }
        Err(error) => panic!("bridge runtime failed: {error}"),
    }
}

/// Exercises image encoding through an authorized native bridge and verifies redacted failures.
#[actix_web::test]
async fn should_compress_images_through_the_native_bridge() {
    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query("UPDATE mp_miniapp.miniapp SET capabilities='[\"media\"]' WHERE app_id=$1")
        .bind::<Text, _>(&stack.app_ref)
        .execute(&mut stack.admin)
        .unwrap();
    let resolver = Resolver::new(&stack);
    let root = resolver.parent.join(&stack.app_ref);
    std::fs::create_dir_all(root.join("usr")).unwrap();
    image::RgbaImage::from_pixel(24, 12, image::Rgba([30, 70, 40, 90]))
        .save(root.join("usr/input.png"))
        .unwrap();
    std::fs::write(root.join("usr/unsupported.gif"), b"GIF89a").unwrap();
    std::fs::File::create(root.join("usr/oversized.png"))
        .unwrap()
        .set_len(32 * 1024 * 1024 + 1)
        .unwrap();
    let (sdk, _) = open_host(&mut stack, resolver, None).await;
    let ticket = sdk
        .prepare_launch(stack.app_ref.clone())
        .await
        .unwrap()
        .ticket
        .unwrap();
    let args = json!({"path":format!("{PREFIX}usr/input.png"), "quality":0.7, "max_width":8, "format":"webp"});
    let unbound = invoke_image(&sdk, &stack.app_ref, &ticket, args.clone())
        .await
        .unwrap_err();
    assert_eq!(unbound["code"], 9011, "{unbound}");
    let app = sdk
        .bind_native_app(stack.app_ref.clone(), ticket.clone())
        .await
        .unwrap();
    let encoded = invoke_image(&sdk, &stack.app_ref, &ticket, args.clone())
        .await
        .unwrap();
    assert_eq!(encoded["width"], 8);
    assert_eq!(encoded["height"], 4);
    let virtual_path = encoded["path"].as_str().unwrap().to_string();
    assert!(virtual_path.starts_with(&format!("{PREFIX}tmp/mp-image-")));
    let decoded = std::fs::read(app.resolve_virtual_path(virtual_path).await.unwrap()).unwrap();
    assert_eq!(encoded["size"], decoded.len());
    assert_eq!(
        image::guess_format(&decoded).unwrap(),
        image::ImageFormat::WebP
    );
    assert_eq!(
        image::load_from_memory(&decoded)
            .unwrap()
            .to_rgba8()
            .get_pixel(3, 2)
            .0[3],
        90
    );

    for (path, code, key) in [
        (
            format!("{PREFIX}usr/missing-secret.png"),
            1600,
            "error.file.not_found",
        ),
        (
            format!("{PREFIX}usr/%2e%2e/private-secret.png"),
            1103,
            "error.permission.denied",
        ),
        (
            format!("{PREFIX}usr/unsupported.gif"),
            9016,
            "sdk.media_unsupported",
        ),
        (
            format!("{PREFIX}usr/oversized.png"),
            1304,
            "error.tenant.quota_exceeded",
        ),
    ] {
        let mut request = args.clone();
        request["path"] = json!(path);
        let body = invoke_image(&sdk, &stack.app_ref, &ticket, request)
            .await
            .unwrap_err();
        assert_eq!(body["code"], code);
        assert_eq!(body["error_key"], key);
        assert_eq!(body["request_id"], "0193fc00-0000-7000-8000-000000000001");
        assert!(!body.to_string().contains("secret.png"));
    }
    let mut invalid = args.clone();
    invalid["quality"] = json!(2);
    assert_eq!(
        invoke_image(&sdk, &stack.app_ref, &ticket, invalid)
            .await
            .unwrap_err()["code"],
        1001
    );
    sdk.close_launch_ticket(ticket.clone(), stack.app_ref.clone())
        .unwrap();
    assert_eq!(
        invoke_image(&sdk, &stack.app_ref, &ticket, args)
            .await
            .unwrap_err()["code"],
        1302
    );
    sdk.shutdown().await.unwrap();
    stack.stop().await;
}
