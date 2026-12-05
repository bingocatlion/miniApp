//! Native launch telemetry contract against the signing and distribution services.

use std::sync::Arc;

use diesel::{
    sql_types::{Jsonb, Uuid as SqlUuid},
    QueryableByName, RunQueryDsl,
};
use ed25519_dalek::SigningKey;
use mp_sdk_ffi::{
    LaunchTrackEvent, LaunchTrackEventKind, MpConfig, MpSdk, MpSdkBuilder, NativeLoginIdKind,
    NativeOtpPurpose, TrackClient, TrackFlushResult,
};
use serde_json::Value;
use uuid::Uuid;

use super::{FixtureSigner, NativeAccountStack, CONTACT, PASSWORD};

#[derive(QueryableByName)]
struct EventBatch {
    #[diesel(sql_type = Jsonb)]
    batch: Value,
}

/// Builds a native host with the same storage and device identity on each opening.
async fn host(stack: &NativeAccountStack) -> Arc<MpSdk> {
    let signer = SigningKey::from_bytes(&[0x67; 32]);
    MpSdkBuilder::for_native_account(
        MpConfig {
            host_key: stack.credential.host_key.clone(),
            host_secret: stack.credential.secret.as_str().to_owned(),
            base_url: stack.origin.clone(),
            auth_issuer: Some(stack.auth_origin.clone()),
            storage_root: stack
                .directory
                .path()
                .join("track-sdk")
                .display()
                .to_string(),
            device_id: "native-track-device".into(),
            platform: "ios".into(),
            device_public_key: signer.verifying_key().to_bytes().to_vec(),
            virtual_file_prefix: None,
            im: None,
        },
        Arc::new(FixtureSigner(signer)),
    )
    .unwrap()
    .build()
    .await
    .unwrap()
}

/// Gets a fresh signed launch and its native telemetry handle.
async fn tracker(sdk: &MpSdk, app_id: &str) -> Arc<TrackClient> {
    let launch = sdk.prepare_launch(app_id.into()).await.unwrap();
    sdk.bind_native_app(app_id.into(), launch.ticket.unwrap())
        .await
        .unwrap()
        .track()
        .unwrap()
}

/// Recovers a native queue after the SDK restarts and checks the actual distribution receipt.
#[actix_web::test]
async fn should_reopen_and_flush_native_launch_events_with_the_bound_release() {
    let mut stack = NativeAccountStack::start().await;
    let sdk = host(&stack).await;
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

    let client = tracker(&sdk, &stack.app_ref).await;
    let timestamp_ms = chrono::Utc::now().timestamp_millis();
    let launch = |timestamp_ms| LaunchTrackEvent {
        kind: LaunchTrackEventKind::Launch,
        timestamp_ms,
        scene: None,
        reason: None,
    };
    let invalid = client
        .track_batch(vec![launch(timestamp_ms), launch(i64::MAX)])
        .await
        .unwrap_err();
    assert_eq!(invalid.failure().code, 1001);
    assert_eq!(client.pending_count().await.unwrap(), 0);
    assert_eq!(client.track(launch(timestamp_ms)).await.unwrap(), 1);
    assert_eq!(
        client
            .track_batch(vec![
                LaunchTrackEvent {
                    kind: LaunchTrackEventKind::UpdateFailed,
                    timestamp_ms,
                    scene: Some(1043),
                    reason: Some("private fixture detail".into()),
                },
                launch(1_000),
            ])
            .await
            .unwrap(),
        3
    );
    sdk.shutdown().await.unwrap();
    assert_eq!(
        client.pending_count().await.unwrap_err().failure().code,
        9010
    );

    let reopened = host(&stack).await;
    let queue = tracker(&reopened, &stack.app_ref).await;
    assert_eq!(queue.pending_count().await.unwrap(), 3);
    assert_eq!(
        queue.flush().await.unwrap(),
        TrackFlushResult::Delivered {
            accepted: 2,
            dropped: 1
        }
    );
    assert_eq!(queue.pending_count().await.unwrap(), 0);
    assert_eq!(queue.flush().await.unwrap(), TrackFlushResult::Empty);
    let rows = diesel::sql_query("SELECT batch FROM mp_dist.sdk_event_inbox WHERE tenant_id=$1")
        .bind::<SqlUuid, _>(stack.tenant)
        .load::<EventBatch>(&mut stack.admin)
        .unwrap();
    assert_eq!(rows.len(), 1);
    let events = rows[0].batch["events"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    for event in events {
        assert_eq!(event["app_id"], stack.app_ref);
        assert_eq!(event["version_code"], 4800);
        assert!(Uuid::parse_str(event["event_id"].as_str().unwrap()).is_ok());
    }
    assert_eq!(events[0]["type"], "launch");
    assert_eq!(events[0]["scene"], "1001");
    assert_eq!(events[1]["type"], "update_failed");
    assert_eq!(events[1]["scene"], "1043");
    assert_eq!(events[1]["reason"], "other");
    reopened.shutdown().await.unwrap();
    stack.stop().await;
}
