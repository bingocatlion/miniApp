//! `mp_platform.idempotency_key` repository (f2 task 9.1).
//!
//! Key `(tenant_id, surface, principal, request_id)`; rows live 24 h. Every function runs on a connection the
//! caller already put inside `TenantTx::run(tenant)` (RLS class A on `tenant_id`), and every statement carries the
//! tenant predicate.

use crate::repository::RepositoryError;
use chrono::{DateTime, Utc};
use diesel::pg::PgConnection;
use diesel::sql_types::{Bytea, Integer, Jsonb, Text, Timestamptz, Uuid as SqlUuid};
use diesel::{QueryableByName, RunQueryDsl};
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

#[derive(QueryableByName)]
struct Row {
    #[diesel(sql_type = Bytea)]
    request_hash: Vec<u8>,
    #[diesel(sql_type = Integer)]
    status_code: i32,
    #[diesel(sql_type = Jsonb)]
    response: serde_json::Value,
    #[diesel(sql_type = Timestamptz)]
    expires_at: DateTime<Utc>,
}

impl From<Row> for StoredResponse {
    fn from(r: Row) -> Self {
        Self {
            request_hash: r.request_hash,
            status_code: u16::try_from(r.status_code).unwrap_or(500),
            response: r.response,
            expires_at: r.expires_at,
        }
    }
}

/// Live (not expired) record for `key` at `now`.
pub fn find(
    conn: &mut PgConnection,
    key: &IdempotencyKey,
    now: DateTime<Utc>,
) -> Result<Option<StoredResponse>, RepositoryError> {
    let rows: Vec<Row> = diesel::sql_query(
        "SELECT request_hash, status_code, response, expires_at FROM mp_platform.idempotency_key \
         WHERE tenant_id = $1 AND surface = $2 AND principal = $3 AND request_id = $4 AND expires_at > $5",
    )
    .bind::<SqlUuid, _>(key.tenant_id)
    .bind::<Text, _>(&key.surface)
    .bind::<Text, _>(&key.principal)
    .bind::<SqlUuid, _>(key.request_id)
    .bind::<Timestamptz, _>(now)
    .load(conn)?;
    let found = rows.into_iter().next().map(StoredResponse::from);
    tracing::debug!(request_id = %key.request_id, surface = %key.surface, hit = found.is_some(), "idempotency find");
    Ok(found)
}

/// Outcome of [`insert`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertOutcome {
    /// The record is saved (new key, or an expired record replaced).
    Inserted,
    /// A live record already holds the key (a concurrent duplicate committed first).
    Conflict,
}

/// Saves the first response for `key`; an expired record with the same key is replaced.
///
/// A concurrent transaction inserting the same key blocks on the primary key until the first one ends; after
/// its commit this returns [`InsertOutcome::Conflict`], after its rollback the insert proceeds.
pub fn insert(
    conn: &mut PgConnection,
    key: &IdempotencyKey,
    request_hash: &[u8],
    status_code: u16,
    response: &serde_json::Value,
    now: DateTime<Utc>,
) -> Result<InsertOutcome, RepositoryError> {
    let expires_at = now + chrono::Duration::seconds(IDEMPOTENCY_TTL_SECS);
    let written = diesel::sql_query(
        "INSERT INTO mp_platform.idempotency_key \
           (tenant_id, surface, principal, request_id, request_hash, status_code, response, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT (tenant_id, surface, principal, request_id) DO UPDATE SET \
           request_hash = EXCLUDED.request_hash, status_code = EXCLUDED.status_code, \
           response = EXCLUDED.response, expires_at = EXCLUDED.expires_at, created_at = now() \
         WHERE mp_platform.idempotency_key.tenant_id = $1 AND mp_platform.idempotency_key.expires_at <= $9",
    )
    .bind::<SqlUuid, _>(key.tenant_id)
    .bind::<Text, _>(&key.surface)
    .bind::<Text, _>(&key.principal)
    .bind::<SqlUuid, _>(key.request_id)
    .bind::<Bytea, _>(request_hash)
    .bind::<Integer, _>(i32::from(status_code))
    .bind::<Jsonb, _>(response)
    .bind::<Timestamptz, _>(expires_at)
    .bind::<Timestamptz, _>(now)
    .execute(conn)?;
    let outcome = if written == 1 {
        InsertOutcome::Inserted
    } else {
        InsertOutcome::Conflict
    };
    tracing::debug!(request_id = %key.request_id, ?outcome, "idempotency insert");
    Ok(outcome)
}
