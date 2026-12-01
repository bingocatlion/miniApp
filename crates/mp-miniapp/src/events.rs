//! Validation of the MiniApp events reported by an SDK.

use chrono::{DateTime, Duration, Utc};
use mp_kernel::ids::PublicIdKind;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Maximum size of one signed distribution event batch.
pub const MAX_EVENTS_PER_BATCH: usize = 500;

/// An SDK event with a canonical application ID and analytics name.
#[derive(Debug, PartialEq, Eq)]
pub struct SdkEvent {
    /// Canonical MiniApp identifier, before the host checks tenant ownership.
    pub app_id: Uuid,
    /// Event name used by analytics consumers.
    pub name: &'static str,
    /// Original occurrence time normalized to UTC.
    pub timestamp: DateTime<Utc>,
}

impl SdkEvent {
    /// Builds the persisted retry key from the original event kind and optional SDK ID.
    pub fn dedup_key(
        &self,
        host: Uuid,
        device: &[u8; 32],
        kind: &str,
        reference: Option<&str>,
    ) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(host.as_bytes());
        digest.update(device);
        if let Some(reference) = reference.filter(|value| !value.is_empty()) {
            digest.update(reference.as_bytes());
        } else {
            digest.update(kind.as_bytes());
            digest.update(self.app_id.as_bytes());
            digest.update(self.timestamp.timestamp_millis().to_be_bytes());
        }
        digest.finalize().into()
    }

    /// Accepts supported event types, canonical app IDs and in-range SDK timestamps.
    pub fn parse(
        kind: &str,
        app_ref: &str,
        timestamp: &str,
        version_code: i64,
        now: DateTime<Utc>,
    ) -> Option<Self> {
        let name = match kind {
            "launch" => "MiniAppLaunch",
            "update_check" => "UpdateCheck",
            "update_downloaded" => "UpdateDownloaded",
            "update_applied" => "UpdateApplied",
            "update_failed" => "UpdateFailed",
            _ => return None,
        };
        let app_id = Uuid::from_u128(PublicIdKind::MiniApp.decode(app_ref)?);
        let timestamp = DateTime::parse_from_rfc3339(timestamp)
            .ok()?
            .with_timezone(&Utc);
        let age = now.signed_duration_since(timestamp);
        if age > Duration::days(7) || age < -Duration::minutes(5) || version_code < 0 {
            return None;
        }
        Some(Self {
            app_id,
            name,
            timestamp,
        })
    }
}
