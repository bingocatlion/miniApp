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

/// Keeps persisted retry keys stable with both supported SDK event ID formats.
#[test]
fn should_reproduce_existing_outbox_retry_keys() {
    let now = DateTime::<Utc>::from_timestamp(1_796_042_400, 0).unwrap();
    let app = PublicIdKind::MiniApp.encode(10_001);
    let kind = "update_applied";
    let event = SdkEvent::parse(kind, &app, &now.to_rfc3339(), 7, now).unwrap();
    let host = Uuid::from_u128(72);
    let device = [0x2a; 32];

    for (reference, expected) in [
        (
            Some("sdk-applied"),
            "a3da0ce0dcb17baa61865a8893000ed7641a07c26578ff1d527cd467cfe72767",
        ),
        (
            None,
            "1d06a51439489d9386456f7ebc2c1eadb3b7560b4d33b584e2def6c12760deb3",
        ),
        (
            Some(""),
            "1d06a51439489d9386456f7ebc2c1eadb3b7560b4d33b584e2def6c12760deb3",
        ),
    ] {
        let key = event.dedup_key(host, &device, kind, reference);
        let actual: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(actual, expected);
    }
}
