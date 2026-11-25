use std::num::NonZeroU16;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use super::AnalyticsError;

/// Maximum number of events selected by the analytics outbox flusher.
pub(super) const MAX_OUTBOX_BATCH: usize = crate::config::ANALYTICS_OUTBOX_MAX_BATCH;

/// A normalized mini-app event selected from the analytics outbox.
#[derive(Clone)]
pub struct AnalyticsOutboxEvent {
    pub outbox_id: i64,
    pub tenant_id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub host_app_id: Uuid,
    pub app_id: Uuid,
    pub version_code: i64,
    pub device_hash: [u8; 32],
    /// Tenant retention plan when the outbox event was normalized.
    pub retention_days: NonZeroU16,
    pub kind: MiniAppAnalyticsKind,
}

/// Event types used by the launch and update analytics metrics.
#[derive(Clone, Copy)]
pub enum MiniAppAnalyticsKind {
    Launch {
        scene: Option<u16>,
    },
    UpdateCheck,
    UpdateDownloaded {
        target_version_code: i64,
        duration_ms: u64,
    },
    UpdateApplied {
        target_version_code: i64,
    },
    UpdateFailed {
        target_version_code: i64,
        reason: AnalyticsUpdateFailure,
    },
}

/// Allowed failure categories for update analytics.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalyticsUpdateFailure {
    Network,
    ShaMismatch,
    Unzip,
    Disk,
    Other,
}

impl AnalyticsUpdateFailure {
    /// Returns the storage label used by the event catalog.
    fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::ShaMismatch => "sha_mismatch",
            Self::Unzip => "unzip",
            Self::Disk => "disk",
            Self::Other => "other",
        }
    }
}

/// Backend-independent columns derived from the typed event.
#[derive(Clone, Default)]
pub(super) struct AnalyticsEventFields {
    pub name: &'static str,
    pub app_id: Option<Uuid>,
    pub host_app_id: Option<Uuid>,
    pub version_code: Option<i64>,
    pub device_hash: Option<[u8; 32]>,
    pub locale: Option<String>,
    pub target_version_code: Option<i64>,
    pub scene: Option<u16>,
    pub reason: Option<&'static str>,
    pub payload: Option<String>,
}

impl MiniAppAnalyticsKind {
    /// Projects the typed fields into the analytics schema.
    pub(super) fn fields(self) -> AnalyticsEventFields {
        use AnalyticsEventFields as Fields;
        match self {
            Self::Launch { scene } => Fields {
                name: "MiniAppLaunch",
                scene,
                ..Fields::default()
            },
            Self::UpdateCheck => Fields {
                name: "UpdateCheck",
                ..Fields::default()
            },
            Self::UpdateDownloaded {
                target_version_code,
                duration_ms,
            } => Fields {
                name: "UpdateDownloaded",
                target_version_code: Some(target_version_code),
                payload: Some(serde_json::json!({"duration_ms": duration_ms}).to_string()),
                ..Fields::default()
            },
            Self::UpdateApplied {
                target_version_code,
            } => Fields {
                name: "UpdateApplied",
                target_version_code: Some(target_version_code),
                ..Fields::default()
            },
            Self::UpdateFailed {
                target_version_code,
                reason,
            } => Fields {
                name: "UpdateFailed",
                target_version_code: Some(target_version_code),
                reason: Some(reason.as_str()),
                ..Fields::default()
            },
        }
    }
}

/// Validates a bounded ordered outbox batch and returns its inclusive ID bounds.
pub(super) fn outbox_batch_bounds(
    mut ids: impl ExactSizeIterator<Item = i64>,
) -> Result<Option<(i64, i64)>, AnalyticsError> {
    let size = ids.len();
    let Some(first) = ids.next() else {
        return Ok(None);
    };
    let invalid =
        || AnalyticsError::Write("invalid analytics outbox batch ID order or size".into());
    if size > MAX_OUTBOX_BATCH || first <= 0 {
        return Err(invalid());
    }
    let mut last = first;
    for id in ids {
        if id <= last {
            return Err(invalid());
        }
        last = id;
    }
    Ok(Some((first, last)))
}
