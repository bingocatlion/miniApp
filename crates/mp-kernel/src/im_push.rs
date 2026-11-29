//! Device ownership and provider identity shared by IM hosts.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Server-verified ownership scope for one device push token.
///
/// ApiMethodId is intentionally absent: it only identifies the wire request
/// type and must never become persisted authorization or token state.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DevicePushTokenScope {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
}

impl DevicePushTokenScope {
    /// Reject invalid identity before dispatching a repository request.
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

/// External push provider selected by an explicitly configured mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePushProvider {
    Fcm,
    Apns,
    Harmony,
}

impl DevicePushProvider {
    /// Returns the provider name stored in configuration and persistence.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fcm => "fcm",
            Self::Apns => "apns",
            Self::Harmony => "harmony",
        }
    }
}
