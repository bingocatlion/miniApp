use chrono::{DateTime, Duration, Utc};
use mp_kernel::ids::PublicIdKind;
use mp_miniapp::events::SdkEvent;
use uuid::Uuid;

/// Validates the event at both inclusive time limits without a platform server.
#[test]
fn should_accept_supported_sdk_event_at_the_inclusive_time_limits() {
    let now = DateTime::<Utc>::from_timestamp(1_796_042_400, 0).unwrap();
    let app = Uuid::from_u128(10_001);
    let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());

    for (kind, name) in [
        ("launch", "MiniAppLaunch"),
        ("update_check", "UpdateCheck"),
        ("update_downloaded", "UpdateDownloaded"),
        ("update_applied", "UpdateApplied"),
        ("update_failed", "UpdateFailed"),
    ] {
        for timestamp in [now - Duration::days(7), now + Duration::minutes(5)] {
            assert_eq!(
                SdkEvent::parse(kind, &app_ref, &timestamp.to_rfc3339(), 0, now),
                Some(SdkEvent {
                    app_id: app,
                    name,
                    timestamp,
                })
            );
        }
    }
}

/// Invalid event fields are dropped without creating an analytics event.
#[test]
fn should_drop_events_with_invalid_report_fields() {
    let now = DateTime::<Utc>::from_timestamp(1_796_042_400, 0).unwrap();
    let app_ref = PublicIdKind::MiniApp.encode(10_001);
    let timestamp = now.to_rfc3339();
    let past = (now - Duration::days(7) - Duration::milliseconds(1)).to_rfc3339();
    let future = (now + Duration::minutes(5) + Duration::milliseconds(1)).to_rfc3339();

    for (kind, app, time, version) in [
        ("unknown", app_ref.as_str(), timestamp.as_str(), 0),
        ("launch", "app-alias", timestamp.as_str(), 0),
        ("launch", app_ref.as_str(), "malformed", 0),
        ("launch", app_ref.as_str(), past.as_str(), 0),
        ("launch", app_ref.as_str(), future.as_str(), 0),
        ("launch", app_ref.as_str(), timestamp.as_str(), -1),
    ] {
        assert!(SdkEvent::parse(kind, app, time, version, now).is_none());
    }
}
