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

/// What the handler's transaction needs to save its response (built from the request's slot in async code,
/// moved into the blocking database task).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyCtx {
    pub key: IdempotencyKey,
    pub request_hash: Vec<u8>,
    /// Localized success message of the envelope, fixed at request time.
    pub message: String,
}

/// Result of an idempotent transaction.
#[derive(Debug, Clone, PartialEq)]
pub enum TxOutcome<T> {
    /// This request executed and its record is saved (or the request takes no part in idempotency).
    Done(T),
    /// A duplicate committed first: its response is replayed, this request's writes were rolled back.
    Replay(StoredResponse),
    /// A duplicate with a different request hash committed first (3900).
    Conflict,
}
