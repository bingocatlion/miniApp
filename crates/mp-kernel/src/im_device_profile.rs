//! Scoped device metadata shared by the IM hosts and repositories.

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// Complete server-verified scope for one device profile.
///
/// Client supplied InitConnection fields must never select this scope.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceProfileScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
}

impl DeviceProfileScope {
    /// Validate the immutable storage scope before reaching a backend.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".to_string());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".to_string());
        }
        if self.user_id <= 0 {
            return Err("user_id must be positive".to_string());
        }
        if self.device_id <= 0 {
            return Err("device_id must be positive".to_string());
        }
        Ok(())
    }
}

/// Bounded, non-sensitive metadata reported during a connection bootstrap.
#[derive(Debug, Clone)]
pub struct NewDeviceProfileEntity {
    pub scope: DeviceProfileScope,
    pub platform: String,
    pub device_model: String,
    pub system_version: String,
    pub app_version: String,
    pub locale: String,
    pub capabilities: Vec<String>,
}

impl NewDeviceProfileEntity {
    /// Validate only data that every native backend can safely persist.
    pub fn validate(&self) -> Result<(), String> {
        self.scope.validate()?;
        for (field, value, maximum) in [
            ("platform", &self.platform, 64),
            ("device_model", &self.device_model, 256),
            ("system_version", &self.system_version, 128),
            ("app_version", &self.app_version, 128),
            ("locale", &self.locale, 64),
        ] {
            if value.trim().is_empty() || value.len() > maximum {
                return Err(format!(
                    "{field} must be non-empty and at most {maximum} bytes"
                ));
            }
        }
        if self.capabilities.len() > 32
            || self
                .capabilities
                .iter()
                .any(|capability| capability.trim().is_empty() || capability.len() > 64)
        {
            return Err(
                "capabilities must contain at most 32 non-empty values of at most 64 bytes"
                    .to_string(),
            );
        }
        Ok(())
    }
}

/// Persisted, server-scoped device profile metadata.
#[derive(Debug, Clone)]
pub struct DeviceProfileEntity {
    pub scope: DeviceProfileScope,
    pub platform: String,
    pub device_model: String,
    pub system_version: String,
    pub app_version: String,
    pub locale: String,
    pub capabilities: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub version: i64,
}
