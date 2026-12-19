//! `mp_platform.idempotency_key` repository (f2 task 9.1).
//!
//! Key `(tenant_id, surface, principal, request_id)`; rows live 24 h. Every function runs on a connection the
//! caller already put inside `TenantTx::run(tenant)` (RLS class A on `tenant_id`), and every statement carries the
//! tenant predicate.
//!
//! The `mp_<d>_app` roles hold only SELECT and INSERT on the table (db/roles.sql), so nothing here updates or
//! deletes: expired rows are removed by the `ttl_cleaner` worker (task 11.5), and until then they still hold
//! their key.

use crate::repository::RepositoryError;
use chrono::{DateTime, Utc};
use diesel::pg::PgConnection;
use diesel::sql_types::{Bytea, Integer, Jsonb, Text, Timestamptz, Uuid as SqlUuid};
use diesel::{QueryableByName, RunQueryDsl};

use super::{IdempotencyCtx, TxOutcome};

pub use super::key::{IdempotencyKey, StoredResponse, IDEMPOTENCY_TTL_SECS};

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
    find_record(conn, key, Some(now))
}

/// Reads the record, optionally filtering out records that are no longer replayable.
fn find_record(
    conn: &mut PgConnection,
    key: &IdempotencyKey,
    after: Option<DateTime<Utc>>,
) -> Result<Option<StoredResponse>, RepositoryError> {
    let rows: Vec<Row> = diesel::sql_query(
        "SELECT request_hash, status_code, response, expires_at FROM mp_platform.idempotency_key \
         WHERE tenant_id = $1 AND surface = $2 AND principal = $3 AND request_id = $4
             AND ($5::timestamptz IS NULL OR expires_at > $5)",
    )
    .bind::<SqlUuid, _>(key.tenant_id)
    .bind::<Text, _>(&key.surface)
    .bind::<Text, _>(&key.principal)
    .bind::<SqlUuid, _>(key.request_id)
    .bind::<diesel::sql_types::Nullable<Timestamptz>, _>(after)
    .load(conn)?;
    let found = rows.into_iter().next().map(StoredResponse::from);
    tracing::debug!(request_id = %key.request_id, surface = %key.surface, hit = found.is_some(), "idempotency find");
    Ok(found)
}

/// Serializes external storage side effects for a key before writing business state.
pub(crate) fn lock_request<T>(
    conn: &mut PgConnection,
    ctx: &IdempotencyCtx,
) -> Result<Option<TxOutcome<T>>, RepositoryError> {
    let key = &ctx.key;
    diesel::sql_query(
        "SELECT pg_advisory_xact_lock(hashtextextended(
            jsonb_build_array($1::uuid, $2::text, $3::text, $4::uuid)::text, 0))",
    )
    .bind::<SqlUuid, _>(key.tenant_id)
    .bind::<Text, _>(&key.surface)
    .bind::<Text, _>(&key.principal)
    .bind::<SqlUuid, _>(key.request_id)
    .execute(conn)?;
    Ok(find_record(conn, key, None)?.map(|stored| {
        if stored.expires_at > Utc::now() && stored.request_hash == ctx.request_hash {
            TxOutcome::Replay(stored)
        } else {
            TxOutcome::Conflict
        }
    }))
}

/// Keeps the endpoint's successful envelope in the same transaction as its upload state.
pub(crate) fn save_success<T: serde::Serialize>(
    conn: &mut PgConnection,
    ctx: &IdempotencyCtx,
    data: &T,
) -> Result<InsertOutcome, RepositoryError> {
    let response = super::tx::success_envelope(&ctx.message, data)?;
    insert(
        conn,
        &ctx.key,
        &ctx.request_hash,
        super::tx::SUCCESS_STATUS,
        &response,
        Utc::now(),
    )
}

/// Outcome of [`insert`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertOutcome {
    /// The record is saved.
    Inserted,
    /// A record already holds the key: a duplicate committed first, or an expired record not yet cleaned.
    Conflict,
}

/// Saves the first response for `key` (INSERT only, see the module docs).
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
         ON CONFLICT (tenant_id, surface, principal, request_id) DO NOTHING",
    )
    .bind::<SqlUuid, _>(key.tenant_id)
    .bind::<Text, _>(&key.surface)
    .bind::<Text, _>(&key.principal)
    .bind::<SqlUuid, _>(key.request_id)
    .bind::<Bytea, _>(request_hash)
    .bind::<Integer, _>(i32::from(status_code))
    .bind::<Jsonb, _>(response)
    .bind::<Timestamptz, _>(expires_at)
    .execute(conn)?;
    let outcome = if written == 1 {
        InsertOutcome::Inserted
    } else {
        InsertOutcome::Conflict
    };
    tracing::debug!(request_id = %key.request_id, ?outcome, "idempotency insert");
    Ok(outcome)
}

/// [`super::IdempotencyStore`] over the PostgreSQL pool: each lookup is one `TenantTx` on a blocking thread.
pub struct PgIdempotencyStore {
    pool: crate::db::DbPool,
}

impl PgIdempotencyStore {
    pub fn new(pool: crate::db::DbPool) -> Self {
        Self { pool }
    }
}

impl super::IdempotencyStore for PgIdempotencyStore {
    fn find(
        &self,
        key: IdempotencyKey,
    ) -> futures_util::future::LocalBoxFuture<
        'static,
        Result<Option<StoredResponse>, crate::errors::ErrorCode>,
    > {
        let pool = self.pool.clone();
        Box::pin(async move {
            let found = tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                crate::repository::diesel_impl::TenantTx::run(&mut conn, key.tenant_id, |c| {
                    find(c, &key, Utc::now())
                })
            })
            .await;
            match found {
                Ok(Ok(found)) => Ok(found),
                Ok(Err(e)) => {
                    tracing::error!(error = %e, "idempotency lookup failed");
                    Err(crate::errors::ErrorCode::ServiceUnavailable)
                }
                Err(e) => {
                    tracing::error!(error = %e, "idempotency lookup task failed");
                    Err(crate::errors::ErrorCode::ServiceUnavailable)
                }
            }
        })
    }
}
