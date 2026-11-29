//! Provider endpoint identity shared by registration and retry storage.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Physical endpoint identity. Raw token material is never part of this key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DeviceTokenEndpointKey {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub token_type: i32,
    pub app_sandbox: bool,
    pub token_hash: String,
}

impl DeviceTokenEndpointKey {
    /// Validate the immutable endpoint identity before persistence.
    pub fn validate(&self) -> Result<(), String> {
        if self.tenant_id.is_nil() {
            return Err("tenant_id must not be nil".into());
        }
        if self.app_id <= 0 {
            return Err("app_id must be positive".into());
        }
        if self.token_type <= 0 {
            return Err("token_type must be positive".into());
        }
        if self.token_hash.trim().is_empty() {
            return Err("token_hash must not be empty".into());
        }
        Ok(())
    }
}
