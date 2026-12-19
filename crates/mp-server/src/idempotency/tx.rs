//! Idempotent business transaction (f2 task 9.3, design §7「唯一键阻塞实现只执行一次」).
//!
//! [`run`] runs the handler's single tenant transaction and, before commit, inserts the idempotency record with
//! the success envelope the client receives. A concurrent duplicate blocks on the record's primary key until the
//! first transaction ends:
//!
//! - first one committed → the insert conflicts, this transaction rolls back its business writes and the stored
//!   response is replayed ([`TxOutcome::Replay`]) — or [`TxOutcome::Conflict`] (3900) when the hash differs or
//!   the key is held by an expired record the `ttl_cleaner` has not removed yet;
//! - first one rolled back → the insert succeeds and this request is the one that executes.
//!
//! Only commits save a record, so failed requests are never replayed. A command that commits an approval can
//! return and store its complete HTTP 202 response via [`run_http`]. Callers pass a context only for catalog
//! methods marked `idempotent: true` (login / refresh responses carry tokens and are never stored).

pub use super::key::{IdempotencyCtx, TxOutcome};
use super::store::{self, InsertOutcome};
use crate::repository::diesel_impl::TenantTx;
use crate::repository::RepositoryError;
use actix_web::http::StatusCode;
use chrono::Utc;
use diesel::pg::PgConnection;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

/// Status code saved with a success envelope (the `Envelope` wrap always answers 200).
pub const SUCCESS_STATUS: u16 = 200;

/// Complete response to a committed write that can return a non-default status.
#[derive(Debug, PartialEq)]
pub struct HttpWriteResponse {
    pub status: StatusCode,
    pub body: Value,
}

/// Rollback reasons of the inner transaction.
enum TxError {
    Repo(RepositoryError),
    KeyTaken,
}

impl From<diesel::result::Error> for TxError {
    fn from(e: diesel::result::Error) -> Self {
        TxError::Repo(e.into())
    }
}

impl From<RepositoryError> for TxError {
    fn from(e: RepositoryError) -> Self {
        TxError::Repo(e)
    }
}

/// Success envelope `{code:0, message, data}` as saved and replayed.
pub fn success_envelope<T: Serialize>(
    message: &str,
    data: &T,
) -> Result<serde_json::Value, RepositoryError> {
    serde_json::to_value(crate::errors::SuccessResponse::with_data(
        message.to_string(),
        data,
    ))
    .map_err(|e| RepositoryError::Serialization(e.to_string()))
}

/// Runs `f` in one `TenantTx` for `tenant_id`; with `ctx`, saves the response record before commit (see module
/// docs). Without `ctx` this is `TenantTx::run`.
pub fn run<T, F>(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    ctx: Option<&IdempotencyCtx>,
    f: F,
) -> Result<TxOutcome<T>, RepositoryError>
where
    T: Serialize,
    F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
{
    run_with_response(conn, tenant_id, ctx, f, |value, message| {
        Ok((SUCCESS_STATUS, success_envelope(message, value)?))
    })
}

/// Persists the actual HTTP status and full envelope of a committed command.
pub fn run_http<F>(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    ctx: Option<&IdempotencyCtx>,
    f: F,
) -> Result<TxOutcome<HttpWriteResponse>, RepositoryError>
where
    F: FnOnce(&mut PgConnection) -> Result<HttpWriteResponse, RepositoryError>,
{
    run_with_response(conn, tenant_id, ctx, f, |response, _| {
        Ok((response.status.as_u16(), response.body.clone()))
    })
}

/// Shares the transaction and race handling across standard and explicit HTTP results.
fn run_with_response<T, F, R>(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    ctx: Option<&IdempotencyCtx>,
    f: F,
    response: R,
) -> Result<TxOutcome<T>, RepositoryError>
where
    F: FnOnce(&mut PgConnection) -> Result<T, RepositoryError>,
    R: FnOnce(&T, &str) -> Result<(u16, Value), RepositoryError>,
{
    let Some(ctx) = ctx else {
        return TenantTx::run(conn, tenant_id, f).map(TxOutcome::Done);
    };
    if ctx.key.tenant_id != tenant_id {
        // RLS would reject the record anyway; fail loudly instead of saving under another tenant.
        return Err(RepositoryError::Validation(format!(
            "idempotency key tenant {} differs from transaction tenant {tenant_id}",
            ctx.key.tenant_id
        )));
    }
    let request_id = ctx.key.request_id;
    let executed = TenantTx::run_with(conn, tenant_id, |c| {
        let value = f(c)?;
        let (status_code, body) = response(&value, &ctx.message)?;
        match store::insert(
            c,
            &ctx.key,
            &ctx.request_hash,
            status_code,
            &body,
            Utc::now(),
        )? {
            InsertOutcome::Inserted => Ok(value),
            InsertOutcome::Conflict => Err(TxError::KeyTaken),
        }
    });
    match executed {
        Ok(value) => {
            tracing::debug!(%request_id, "idempotent transaction committed with its record");
            Ok(TxOutcome::Done(value))
        }
        Err(TxError::Repo(e)) => Err(e),
        Err(TxError::KeyTaken) => {
            let stored = TenantTx::run(conn, tenant_id, |c| store::find(c, &ctx.key, Utc::now()))?;
            let outcome = match stored {
                Some(s) if s.request_hash == ctx.request_hash => TxOutcome::Replay(s),
                Some(_) => TxOutcome::Conflict,
                None => {
                    // An expired record still holds the key until `ttl_cleaner` removes it: the client reused a
                    // request id after 24 h, which is a different request.
                    tracing::warn!(%request_id, "request id reused after its record expired");
                    TxOutcome::Conflict
                }
            };
            tracing::debug!(
                %request_id,
                replay = matches!(outcome, TxOutcome::Replay(_)),
                "idempotent transaction lost the key race, rolled back"
            );
            Ok(outcome)
        }
    }
}
