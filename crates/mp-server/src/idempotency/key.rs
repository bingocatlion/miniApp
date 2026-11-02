//! Idempotency record identity and saved response (`_conventions/api-conventions.md` §4).

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// Retention of an idempotency record (24 h).
pub const IDEMPOTENCY_TTL_SECS: i64 = 24 * 3600;

/// Identity of one idempotent request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IdempotencyKey {
    pub tenant_id: Uuid,
    /// Surface name (`dev`, `tenant`, `admin`, `public`, `dist`, `oauth`, `open`).
    pub surface: String,
    /// Caller: `u:{id}` (console), credential subject (dist / open / oauth), `anon:<hmac(ip)>` (public).
    pub principal: String,
    pub request_id: Uuid,
}

/// Response saved with the first execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredResponse {
    /// SHA-256 of the normalized request (`request_hash`).
    pub request_hash: Vec<u8>,
    pub status_code: u16,
    pub response: serde_json::Value,
    pub expires_at: DateTime<Utc>,
}
