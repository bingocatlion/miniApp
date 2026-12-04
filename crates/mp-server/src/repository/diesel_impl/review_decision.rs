//! Tenant review decisions under the application, version and review transaction locks.

use crate::{
    errors::{ErrorCode, JsonApiError},
    repository::RepositoryError,
    revision::check_revision,
};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Jsonb, Nullable, Text, Uuid as SqlUuid},
};
use serde_json::Value;
use uuid::Uuid;

/// Public rejections and internal failures of a review transaction.
#[derive(Debug)]
pub enum ReviewDecisionError {
    /// Decision rejected by a console contract guard.
    Rejected(JsonApiError),
    /// Failure in PostgreSQL or persisted review data.
    Database(RepositoryError),
}

impl From<diesel::result::Error> for ReviewDecisionError {
    /// Preserves the error for rollback by the tenant transaction runner.
    fn from(error: diesel::result::Error) -> Self {
        Self::Database(error.into())
    }
}

impl From<JsonApiError> for ReviewDecisionError {
    /// Preserves the rejection and its field or revision details.
    fn from(error: JsonApiError) -> Self {
        Self::Rejected(error)
    }
}

/// The two decisions accepted by the console contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewVerdict {
    Approve,
    Reject,
}

/// Decision and validated template snapshot ready for the state transition.
#[derive(Debug)]
pub struct PreparedDecision {
    pub verdict: ReviewVerdict,
    pub checklist: Value,
    pub reason: Option<String>,
}

#[derive(QueryableByName)]
struct Target {
    #[diesel(sql_type = SqlUuid)]
    version_id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    miniapp_id: Uuid,
}

#[derive(QueryableByName)]
struct AppLock {
    #[diesel(sql_type = SqlUuid, column_name = id)]
    _id: Uuid,
}

#[derive(QueryableByName)]
struct VersionLock {
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = BigInt)]
    submitted_by: i64,
}

#[derive(QueryableByName)]
struct ReviewLock {
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    claimed_by: Option<i64>,
    #[diesel(sql_type = BigInt)]
    revision: i64,
    #[diesel(sql_type = Jsonb)]
    checklist: Value,
}

/// Verifies the actor, scope, revision and decision input inside a tenant transaction.
pub fn prepare_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    review_id: Uuid,
    body: &Value,
) -> Result<PreparedDecision, ReviewDecisionError> {
    let (version, review) = lock_in(conn, tenant, review_id)?;
    if review.claimed_by != Some(actor) {
        return Err(JsonApiError::new(ErrorCode::ReviewNotClaimed).into());
    }
    if version.submitted_by == actor {
        return Err(JsonApiError::new(ErrorCode::ReviewerConflict).into());
    }
    let expected = body["expected_revision"]
        .as_i64()
        .ok_or_else(|| invalid("expected_revision", "integer_required"))?;
    tracing::debug!(tenant_id = %tenant, %review_id, expected_revision = expected, "validating tenant review decision");
    check_revision(expected, review.revision)?;
    if review.state != "claimed" {
        return Err(JsonApiError::new(ErrorCode::ReviewNotClaimed).into());
    }
    if version.state != "tenant_review" {
        return Err(JsonApiError::new(ErrorCode::VersionStateInvalid).into());
    }

    let verdict = match body["decision"].as_str() {
        Some("approve") => ReviewVerdict::Approve,
        Some("reject") => ReviewVerdict::Reject,
        _ => return Err(invalid("decision", "invalid_decision")),
    };
    let reason = match &body["reason"] {
        Value::Null => None,
        Value::String(reason) if reason.trim().is_empty() => None,
        Value::String(reason) => Some(reason.trim().to_owned()),
        _ => return Err(invalid("reason", "string_required")),
    };
    if verdict == ReviewVerdict::Reject
        && reason
            .as_deref()
            .is_none_or(|reason| reason.chars().count() < 10)
    {
        return Err(invalid("reason", "min_length"));
    }
    let checklist = apply_answers(review.checklist, &body["checklist"])?;
    Ok(PreparedDecision {
        verdict,
        checklist,
        reason,
    })
}

/// Resolves the tenant-only target then locks and rechecks each parent in workflow order.
fn lock_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    review_id: Uuid,
) -> Result<(VersionLock, ReviewLock), ReviewDecisionError> {
    let target = diesel::sql_query(
        "SELECT r.version_id, v.miniapp_id
           FROM mp_review.review r
           JOIN mp_miniapp.miniapp_version v ON v.id = r.version_id AND v.tenant_id = $1
          WHERE r.tenant_id = $1 AND r.id = $2 AND r.stage = 'tenant'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(review_id)
    .get_result::<Target>(conn)
    .optional()?
    .ok_or_else(not_found)?;

    diesel::sql_query(
        "SELECT id FROM mp_miniapp.miniapp WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(target.miniapp_id)
    .get_result::<AppLock>(conn)
    .optional()?
    .ok_or_else(not_found)?;
    let version = diesel::sql_query(
        "SELECT state, submitted_by FROM mp_miniapp.miniapp_version
          WHERE tenant_id = $1 AND id = $2 AND miniapp_id = $3 FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(target.version_id)
    .bind::<SqlUuid, _>(target.miniapp_id)
    .get_result::<VersionLock>(conn)
    .optional()?
    .ok_or_else(not_found)?;
    let review = diesel::sql_query(
        "SELECT state, claimed_by, revision, checklist FROM mp_review.review
          WHERE tenant_id = $1 AND id = $2 AND version_id = $3 AND stage = 'tenant' FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(review_id)
    .bind::<SqlUuid, _>(target.version_id)
    .get_result::<ReviewLock>(conn)
    .optional()?
    .ok_or_else(not_found)?;
    Ok((version, review))
}

/// Copies only accepted answers into the persisted template snapshot.
fn apply_answers(mut snapshot: Value, answers: &Value) -> Result<Value, ReviewDecisionError> {
    let mut answers = answers
        .as_object()
        .ok_or_else(|| invalid("checklist", "object_required"))?
        .clone();
    let template = snapshot.as_object_mut().ok_or_else(invalid_snapshot)?;
    if let Some(items) = template.get_mut("items") {
        for item in items.as_array_mut().ok_or_else(invalid_snapshot)? {
            let key = item["key"]
                .as_str()
                .filter(|key| !key.is_empty())
                .ok_or_else(invalid_snapshot)?;
            let required = item
                .get("required")
                .map(|value| value.as_bool().ok_or_else(invalid_snapshot))
                .transpose()?
                .unwrap_or(false);
            let field = format!("checklist.{key}");
            match answers.remove(key) {
                None | Some(Value::Null) if required => return Err(invalid(&field, "required")),
                Some(Value::Null) => item["value"] = Value::Null,
                Some(value) if answer_matches(item, &value) => item["value"] = value,
                Some(_) => return Err(invalid(&field, "invalid_value")),
                None => {}
            }
        }
    }
    if let Some(key) = answers.keys().next() {
        return Err(invalid(&format!("checklist.{key}"), "unknown_item"));
    }
    Ok(snapshot)
}

/// Supports legacy snapshots without a kind and validates typed template answers.
fn answer_matches(item: &Value, value: &Value) -> bool {
    let nonempty_text = value.as_str().is_some_and(|text| !text.trim().is_empty());
    match item["kind"].as_str() {
        Some("bool") => value.is_boolean(),
        Some("text") => nonempty_text,
        Some("choice") => {
            nonempty_text
                && item["choices"]
                    .as_array()
                    .is_some_and(|choices| choices.contains(value))
        }
        None => value.is_boolean() || nonempty_text,
        Some(_) => false,
    }
}

/// Uses the same response for missing reviews and out-of-scope reviews.
fn not_found() -> JsonApiError {
    JsonApiError::new(ErrorCode::ResourceNotFound)
}

/// Returns field details that the review form can map back to its controls.
fn invalid(field: &str, reason: &str) -> ReviewDecisionError {
    JsonApiError::invalid_fields(&[(field, reason)]).into()
}

/// Fails closed on a damaged persisted template.
fn invalid_snapshot() -> ReviewDecisionError {
    ReviewDecisionError::Database(RepositoryError::Validation(
        "invalid review checklist snapshot".into(),
    ))
}
