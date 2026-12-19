//! Telemetry input shared by the native session and application bridge.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use super::DistEvent;
use crate::mini_updates::launch::LaunchInfo;

/// Launch and update events that can be recorded under an admitted launch.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchTrackEventKind {
    Launch,
    UpdateCheck,
    UpdateDownloaded,
    UpdateApplied,
    UpdateFailed,
}

/// Host event input. The app reference and release version come from the session's ticket.
pub struct LaunchTrackEvent {
    pub kind: LaunchTrackEventKind,
    pub timestamp_ms: i64,
    pub scene: Option<u32>,
    pub reason: Option<String>,
}

impl LaunchTrackEvent {
    /// Builds a platform event using the selected release and bounded failure reason.
    pub(crate) fn into_event(self, app_id: &str, release: &LaunchInfo) -> Option<DistEvent> {
        let (kind, reason) = match self.kind {
            LaunchTrackEventKind::Launch => ("launch", None),
            LaunchTrackEventKind::UpdateCheck => ("update_check", None),
            LaunchTrackEventKind::UpdateDownloaded => ("update_downloaded", None),
            LaunchTrackEventKind::UpdateApplied => ("update_applied", None),
            LaunchTrackEventKind::UpdateFailed => {
                let reason = self
                    .reason
                    .as_deref()
                    .filter(|reason| {
                        matches!(*reason, "network" | "sha_mismatch" | "unzip" | "disk")
                    })
                    .unwrap_or("other");
                ("update_failed", Some(reason.to_owned()))
            }
        };
        Some(DistEvent {
            app_id: app_id.to_owned(),
            event_id: Some(Uuid::new_v4().to_string()),
            locale: "und".into(),
            reason,
            scene: self.scene.unwrap_or(release.scene).to_string(),
            ts: DateTime::<Utc>::from_timestamp_millis(self.timestamp_ms)?.to_rfc3339(),
            r#type: kind.into(),
            version_code: release.version_code,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_emit_only_known_failure_reasons_from_host_telemetry() {
        let release: LaunchInfo = serde_json::from_value(serde_json::json!({
            "version_code": 1,
            "version_name": "1.0",
            "scene": 1001,
            "from_cache": false
        }))
        .unwrap();

        for (input, expected) in [
            (Some("network"), "network"),
            (Some("sha_mismatch"), "sha_mismatch"),
            (Some("unzip"), "unzip"),
            (Some("disk"), "disk"),
            (Some("arbitrary host text"), "other"),
            (None, "other"),
        ] {
            let event = LaunchTrackEvent {
                kind: LaunchTrackEventKind::UpdateFailed,
                timestamp_ms: 1_800_000_000_000,
                scene: None,
                reason: input.map(str::to_owned),
            }
            .into_event("fixture-app", &release)
            .unwrap();
            assert_eq!(event.reason.as_deref(), Some(expected));
        }
    }
}
