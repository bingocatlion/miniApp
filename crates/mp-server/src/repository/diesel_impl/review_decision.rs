//! Tenant review decisions under the application, version and review transaction locks.

use crate::{
    audit::{AuditDetails, AuditEntry, AuditWriter},
    errors::{ErrorCode, JsonApiError},
    outbox::{
        search::{IndexKind, SearchOp, SearchOutboxWriter},
        NewAnalyticsOutbox, NewMailOutbox, NewWebhookOutbox, OutboxWriter, PostgresOutboxWriter,
        TenantTxConn,
    },
    repository::RepositoryError,
    revision::check_revision,
};
use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Integer, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid},
};
use serde_json::{json, Value};
use uuid::Uuid;
use xxhash_rust::xxh64::xxh64;

const REVIEW_SAMPLE_SEED: u64 = 0x6d70_7265_7669_6577;
const DECIDED_EVENT: &str = "review.decided";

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

impl From<RepositoryError> for ReviewDecisionError {
    /// Carries a transactional write failure to the caller.
    fn from(error: RepositoryError) -> Self {
        Self::Database(error)
    }
}

/// The two decisions accepted by the console contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewVerdict {
    Approve,
    Reject,
}

impl ReviewVerdict {
    /// Formats the decision for webhook and analytics payloads.
    fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
        }
    }

    /// Gives the matching terminal review state.
    fn state(self) -> &'static str {
        match self {
            Self::Approve => "approved",
            Self::Reject => "rejected",
        }
    }
}

/// Decision and validated template snapshot ready for the state transition.
#[derive(Debug)]
pub struct PreparedDecision {
    pub verdict: ReviewVerdict,
    pub checklist: Value,
    pub reason: Option<String>,
}

/// Observable result of applying a tenant review decision.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DecisionResult {
    pub review_id: Uuid,
    pub revision: i64,
    pub review_state: String,
    pub version_id: Uuid,
    pub version_state: String,
    pub platform_review_id: Option<Uuid>,
}

/// Applies a tenant review and enqueues its consequences in the caller's transaction.
pub fn decide_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    review_id: Uuid,
    request_id: Uuid,
    body: &Value,
) -> Result<DecisionResult, ReviewDecisionError> {
    let locked = lock_for_actor_in(conn, tenant, actor, review_id)?;
    decide_locked_in(conn, locked, request_id, body)
}

/// Applies a verdict to the same rows locked for authorization and replay.
pub(crate) fn decide_locked_in(
    conn: &mut PgConnection,
    locked: LockedReview,
    request_id: Uuid,
    body: &Value,
) -> Result<DecisionResult, ReviewDecisionError> {
    let LockedReview {
        tenant,
        actor,
        id: review_id,
        ..
    } = locked;
    let prepared = prepare_locked(&locked, body)?;
    let version_id = locked.target.version_id;
    let sampled = prepared.verdict == ReviewVerdict::Approve
        && needs_platform_review(conn, tenant, version_id, &locked.review.checklist)?;
    let review_state = prepared.verdict.state();
    let version_state = if sampled {
        "platform_review"
    } else {
        review_state
    };
    let now = Utc::now();
    let revision = diesel::sql_query(
        "UPDATE mp_review.review
            SET state=$4, decided_by=$5, decided_at=$6, reason=$7, checklist=$8, revision=revision+1
          WHERE tenant_id=$1 AND id=$2 AND version_id=$3 AND stage='tenant'
          RETURNING revision",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(review_id)
    .bind::<SqlUuid, _>(version_id)
    .bind::<Text, _>(review_state)
    .bind::<BigInt, _>(actor)
    .bind::<Timestamptz, _>(now)
    .bind::<Nullable<Text>, _>(prepared.reason.as_deref())
    .bind::<Jsonb, _>(&prepared.checklist)
    .get_result::<Revision>(conn)?
    .revision;
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp_version
            SET state=$4, approved_at=$5, revision=revision+1
          WHERE tenant_id=$1 AND id=$2 AND miniapp_id=$3
          RETURNING revision",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(version_id)
    .bind::<SqlUuid, _>(locked.target.miniapp_id)
    .bind::<Text, _>(version_state)
    .bind::<Nullable<Timestamptz>, _>((version_state == "approved").then_some(now))
    .get_result::<Revision>(conn)?;
    let platform_review_id = if sampled {
        Some(queue_platform_review(
            conn,
            tenant,
            version_id,
            now,
            &prepared.checklist,
        )?)
    } else {
        None
    };
    let result = DecisionResult {
        review_id,
        revision,
        review_state: review_state.into(),
        version_id,
        version_state: version_state.into(),
        platform_review_id,
    };
    let mut scoped = TenantTxConn::new(conn, tenant);
    AuditWriter.write_in(
        &mut scoped,
        AuditEntry {
            surface: "tenant".into(),
            actor_kind: "user".into(),
            actor_id: actor.to_string(),
            action: "tenant.reviews.decide".into(),
            resource_ref: review_id.to_string(),
            created_at: now,
            details: AuditDetails::Admin {
                request_id,
                before: json!({"state":locked.review.state, "revision":locked.review.revision,
                               "version_state":locked.version.state}),
                after: serde_json::to_value(&result).map_err(RepositoryError::from)?,
            },
        },
    )?;
    enqueue_effects(&mut scoped, &locked, &prepared, review_id, now)?;
    tracing::debug!(tenant_id = %tenant, %review_id, revision, version_state, "recorded tenant review decision");
    Ok(result)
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
    #[diesel(sql_type = SqlUuid)]
    org_id: Uuid,
}

#[derive(QueryableByName)]
struct VersionLock {
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = BigInt)]
    submitted_by: i64,
    #[diesel(sql_type = Text)]
    version_name: String,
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
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

/// Target and current reviewer resolved in a single tenant transaction.
pub(crate) struct LockedReview {
    tenant: Uuid,
    actor: i64,
    id: Uuid,
    target: Target,
    app: AppLock,
    version: VersionLock,
    review: ReviewLock,
}

#[derive(QueryableByName)]
struct Revision {
    #[diesel(sql_type = BigInt)]
    revision: i64,
}

#[derive(QueryableByName)]
struct ReviewPolicy {
    #[diesel(sql_type = Text)]
    mode: String,
    #[diesel(sql_type = Integer)]
    ratio: i32,
}

/// Uses the submission's mode snapshot and the current plan's sampling ratio.
fn needs_platform_review(
    conn: &mut PgConnection,
    tenant: Uuid,
    version: Uuid,
    checklist: &Value,
) -> Result<bool, ReviewDecisionError> {
    let snapshot = checklist.get("__mode");
    if snapshot.and_then(Value::as_str) == Some("tenant_only") {
        return Ok(false);
    }
    let policy = diesel::sql_query(
        "SELECT COALESCE(s.review_mode_override, p.review_mode, 'tenant_then_platform') AS mode,
                COALESCE(p.platform_sample_ratio, 20) AS ratio
           FROM public.tenants t
           LEFT JOIN mp_saas.tenant_settings s ON s.tenant_id=t.id
           LEFT JOIN LATERAL (
               SELECT review_mode, platform_sample_ratio FROM mp_saas.tenant_plan
                WHERE id=t.plan_id OR (t.plan_id IS NULL AND is_default)
                ORDER BY id LIMIT 1
           ) p ON true
          WHERE t.id=$1",
    )
    .bind::<SqlUuid, _>(tenant)
    .get_result::<ReviewPolicy>(conn)?;
    let mode = match snapshot {
        Some(value) => value.as_str().ok_or_else(invalid_snapshot)?,
        None => policy.mode.as_str(),
    };
    match mode {
        "tenant_only" => Ok(false),
        "tenant_then_platform" => {
            Ok(xxh64(version.as_bytes(), REVIEW_SAMPLE_SEED) % 100 < policy.ratio as u64)
        }
        _ => Err(JsonApiError::new(ErrorCode::VersionStateInvalid).into()),
    }
}

#[derive(QueryableByName)]
struct PlatformTemplate {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Jsonb)]
    checklist: Value,
}

#[derive(QueryableByName)]
struct ReviewId {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

/// Creates the sampled platform review using a fresh template and assigns its due time.
fn queue_platform_review(
    conn: &mut PgConnection,
    tenant: Uuid,
    version: Uuid,
    now: DateTime<Utc>,
    mode_snapshot: &Value,
) -> Result<Uuid, ReviewDecisionError> {
    let template = diesel::sql_query(
        "SELECT id, checklist FROM mp_review.review_template
          WHERE (tenant_id=$1 OR tenant_id IS NULL) AND is_default
            AND checklist->>'stage'='platform'
          ORDER BY (tenant_id IS NOT NULL) DESC, id LIMIT 1",
    )
    .bind::<SqlUuid, _>(tenant)
    .get_result::<PlatformTemplate>(conn)
    .optional()?;
    let mut checklist = match template {
        Some(template) => json!({"template_id":template.id, "items":template.checklist["items"]}),
        None => json!({"items": default_platform_items()}),
    };
    checklist["__mode"] = mode_snapshot
        .get("__mode")
        .cloned()
        .unwrap_or(json!("tenant_then_platform"));
    for item in checklist["items"]
        .as_array_mut()
        .ok_or_else(invalid_snapshot)?
    {
        let fields = item.as_object_mut().ok_or_else(invalid_snapshot)?;
        fields.insert("value".into(), Value::Null);
    }
    let row = diesel::sql_query(
        "INSERT INTO mp_review.review (tenant_id,version_id,stage,state,sampled,checklist,due_at,created_at)
         VALUES ($1,$2,'platform','pending',true,$3,$4 + make_interval(hours=>mp_review.platform_sla_hours()),$4)
         RETURNING id",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(version)
    .bind::<Jsonb, _>(checklist)
    .bind::<Timestamptz, _>(now)
    .get_result::<ReviewId>(conn)?;
    diesel::sql_query("SELECT mp_review.queue_platform_review_notice($1)")
        .bind::<SqlUuid, _>(row.id)
        .execute(conn)?;
    Ok(row.id)
}

/// Built-in checklist when operators have yet to configure a platform template.
fn default_platform_items() -> Vec<Value> {
    [
        ("content_compliance", "内容合规", "Content compliance", "コンテンツの適合性"),
        ("privacy_policy_present", "已提供隐私政策", "Privacy policy present", "プライバシーポリシーあり"),
        ("scope_purpose_reasonable", "权限用途合理", "Reasonable scope purpose", "権限の用途が妥当"),
        ("no_external_payment", "没有外部支付", "No external payment", "外部決済なし"),
        ("scan_warnings_reviewed", "已检查扫描警告", "Scan warnings reviewed", "スキャン警告を確認済み"),
    ]
    .into_iter()
    .map(|(key, zh, en, ja)| json!({
        "key":key, "required":true, "kind":"bool", "label_i18n":{"zh-CN":zh,"en-US":en,"ja-JP":ja}
    }))
    .collect()
}

#[derive(QueryableByName)]
struct WebhookClient {
    #[diesel(sql_type = Text)]
    client_id: String,
}

#[derive(QueryableByName)]
struct Recipient {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Text)]
    email: String,
    #[diesel(sql_type = Text)]
    locale: String,
}

/// Records only subscribed deliveries, and indexes the version after every committed verdict.
fn enqueue_effects(
    tx: &mut TenantTxConn<'_>,
    locked: &LockedReview,
    decision: &PreparedDecision,
    review_id: Uuid,
    now: DateTime<Utc>,
) -> Result<(), ReviewDecisionError> {
    let tenant = tx.tenant_id();
    let version = locked.target.version_id;
    let payload = json!({
        "version_ref":version, "version_name":locked.version.version_name,
        "stage":"tenant", "decision":decision.verdict.as_str(), "reason":decision.reason,
    });
    let clients = diesel::sql_query(
        "SELECT client_id FROM mp_auth.oauth_client
          WHERE tenant_id=$1 AND miniapp_id=$2 AND webhook_disabled_at IS NULL
            AND webhook_url IS NOT NULL AND $3=ANY(webhook_events)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(locked.target.miniapp_id)
    .bind::<Text, _>(DECIDED_EVENT)
    .load::<WebhookClient>(tx.connection())?;
    for client in clients {
        PostgresOutboxWriter.write_webhook(
            tx,
            NewWebhookOutbox {
                client_id: client.client_id,
                event: DECIDED_EVENT.into(),
                event_id: Uuid::now_v7(),
                payload: payload.clone(),
            },
        )?;
    }
    let recipients = diesel::sql_query(
        "SELECT u.id, u.email::text AS email, COALESCE(u.locale,t.default_locale) AS locale
           FROM public.users u JOIN public.tenants t ON t.id=u.tenant_id
          WHERE u.tenant_id=$1 AND u.is_active AND u.deleted_at IS NULL
            AND (u.id=$2 OR EXISTS (
                SELECT 1 FROM mp_developer.developer_member m
                JOIN mp_developer.developer_org o ON o.id=m.org_id AND o.tenant_id=$1
                WHERE m.org_id=$3 AND m.user_id=u.id AND m.state='active' AND m.role IN ('owner','admin')
            ))",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<BigInt, _>(locked.version.submitted_by)
    .bind::<SqlUuid, _>(locked.app.org_id)
    .load::<Recipient>(tx.connection())?;
    for recipient in recipients {
        diesel::sql_query(
            "INSERT INTO mp_notify.inbox_item (tenant_id,surface,recipient_user_id,kind,title_key,params)
             VALUES ($1,'dev',$2,$3,$3,$4)",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(recipient.id)
        .bind::<Text, _>(DECIDED_EVENT)
        .bind::<Jsonb, _>(&payload)
        .execute(tx.connection())?;
        PostgresOutboxWriter.write_mail(
            tx,
            NewMailOutbox {
                to_addr: recipient.email,
                template: DECIDED_EVENT.into(),
                locale: recipient.locale,
                params: payload.clone(),
            },
        )?;
    }
    PostgresOutboxWriter.write_analytics(tx, NewAnalyticsOutbox {
        event: "ReviewDecided".into(),
        ts: now,
        payload: json!({
            "app_id":locked.target.miniapp_id, "version_id":version, "stage":"tenant",
            "decision":decision.verdict.as_str(),
            "duration_secs":now.signed_duration_since(locked.review.created_at).num_seconds().max(0),
        }),
        dedup_key: Some(format!("review:{review_id}:{}", decision.verdict.state())),
    })?;
    PostgresOutboxWriter.enqueue(tx, IndexKind::Versions, version, SearchOp::Upsert)?;
    Ok(())
}

/// Verifies the actor, scope, revision and decision input inside a tenant transaction.
pub fn prepare_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    review_id: Uuid,
    body: &Value,
) -> Result<PreparedDecision, ReviewDecisionError> {
    let locked = lock_for_actor_in(conn, tenant, actor, review_id)?;
    prepare_locked(&locked, body)
}

/// Validates decision input against the rows already locked in this transaction.
fn prepare_locked(
    locked: &LockedReview,
    body: &Value,
) -> Result<PreparedDecision, ReviewDecisionError> {
    let LockedReview {
        tenant,
        id: review_id,
        version,
        review,
        ..
    } = locked;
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
    let checklist = apply_answers(review.checklist.clone(), &body["checklist"])?;
    Ok(PreparedDecision {
        verdict,
        checklist,
        reason,
    })
}

/// Resolves the tenant-only target, locks it in workflow order and checks the current reviewer.
pub(crate) fn lock_for_actor_in(
    conn: &mut PgConnection,
    tenant: Uuid,
    actor: i64,
    review_id: Uuid,
) -> Result<LockedReview, ReviewDecisionError> {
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

    let app = diesel::sql_query(
        "SELECT org_id FROM mp_miniapp.miniapp WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(target.miniapp_id)
    .get_result::<AppLock>(conn)
    .optional()?
    .ok_or_else(not_found)?;
    let version = diesel::sql_query(
        "SELECT state, submitted_by, version_name FROM mp_miniapp.miniapp_version
          WHERE tenant_id = $1 AND id = $2 AND miniapp_id = $3 FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(target.version_id)
    .bind::<SqlUuid, _>(target.miniapp_id)
    .get_result::<VersionLock>(conn)
    .optional()?
    .ok_or_else(not_found)?;
    let review = diesel::sql_query(
        "SELECT state, claimed_by, revision, checklist, created_at FROM mp_review.review
          WHERE tenant_id = $1 AND id = $2 AND version_id = $3 AND stage = 'tenant' FOR UPDATE",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(review_id)
    .bind::<SqlUuid, _>(target.version_id)
    .get_result::<ReviewLock>(conn)
    .optional()?
    .ok_or_else(not_found)?;
    if review.claimed_by != Some(actor) {
        return Err(JsonApiError::new(ErrorCode::ReviewNotClaimed).into());
    }
    if version.submitted_by == actor {
        return Err(JsonApiError::new(ErrorCode::ReviewerConflict).into());
    }
    Ok(LockedReview {
        tenant,
        actor,
        id: review_id,
        target,
        app,
        version,
        review,
    })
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
