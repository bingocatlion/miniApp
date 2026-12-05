//! Tenant- and organization-scoped release writes.

use chrono::{DateTime, Utc};
use diesel::{
    prelude::*,
    sql_types::{
        Array, BigInt, Binary, Bool, Integer, Jsonb, Nullable, Text, Timestamptz, Uuid as SqlUuid,
    },
};
use mp_contract::{
    DevReleasesCreate, DevReleasesCreateRequest, DevReleasesCreateResponse,
    DevReleasesCreateResponseRelease, MethodSpec,
};
use mp_kernel::ids::PublicIdKind;
use mp_miniapp::distribution::DiminaVersion;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    audit::{AuditDetails, AuditEntry, AuditLogManager, AuditWriter},
    errors::{ErrorCode, JsonApiError},
    idempotency::{store, tx, IdempotencyCtx, TxOutcome},
    outbox::{
        search::{IndexKind, SearchOp, SearchOutboxWriter},
        NewAnalyticsOutbox, NewWebhookOutbox, OutboxWriter, PostgresOutboxWriter, TenantTxConn,
    },
    repository::RepositoryError,
    revision::check_revision,
};

use super::TenantTx;

mod history;
mod listing;
mod rollback;
mod rollout;
pub(crate) use history::list_history;
pub(crate) use listing::{ChangeListing, ListingAction, ListingResponse};
pub(crate) use rollback::RollbackRelease;
pub(crate) use rollout::RolloutRelease;

const PUBLISHED: &str = "release.published";

/// A rejected release command or an internal failure that aborts its transaction.
#[derive(Debug)]
pub(crate) enum ReleaseError {
    Rejected(JsonApiError),
    Repository(RepositoryError),
}

impl From<JsonApiError> for ReleaseError {
    fn from(error: JsonApiError) -> Self {
        Self::Rejected(error)
    }
}

impl From<RepositoryError> for ReleaseError {
    fn from(error: RepositoryError) -> Self {
        Self::Repository(error)
    }
}

impl From<diesel::result::Error> for ReleaseError {
    fn from(error: diesel::result::Error) -> Self {
        Self::Repository(error.into())
    }
}

/// Current mini-app and authority of the actor within its owning organization.
#[derive(QueryableByName)]
struct AuthorizedApp {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    org_id: Uuid,
    #[diesel(sql_type = Text)]
    app_id: String,
    #[diesel(sql_type = Text)]
    listing: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Text)]
    org_state: String,
    #[diesel(sql_type = Nullable<Text>)]
    tenant_state: Option<String>,
    #[diesel(sql_type = Text)]
    role: String,
    #[diesel(sql_type = BigInt)]
    revision: i64,
    #[diesel(sql_type = Jsonb)]
    capabilities: Value,
    #[diesel(sql_type = Array<Text>)]
    approved_scopes: Vec<String>,
    #[diesel(sql_type = Nullable<Text>)]
    min_dimina_version: Option<String>,
}

/// Authorization context set by the authenticated developer surface.
pub(crate) struct ReleaseActor {
    pub tenant: Uuid,
    pub user: i64,
    pub request_id: Uuid,
}

/// Package identity used to bind an object-store check to the subsequent database write.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReleasePackage {
    artifact: Uuid,
    pub app: Uuid,
    pub key: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

#[derive(QueryableByName)]
struct VersionForRelease {
    #[diesel(sql_type = Text)]
    version_name: String,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Array<Text>)]
    declared_capabilities: Vec<String>,
    #[diesel(sql_type = Array<Text>)]
    declared_scopes: Vec<String>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    artifact: Option<Uuid>,
    #[diesel(sql_type = Nullable<Text>)]
    storage_key: Option<String>,
    #[diesel(sql_type = Nullable<BigInt>)]
    size_bytes: Option<i64>,
    #[diesel(sql_type = Nullable<Binary>)]
    sha256: Option<Vec<u8>>,
}

impl VersionForRelease {
    /// Returns a proof scope only when the version has a valid artifact in the same application.
    fn package(&self, app: Uuid) -> Option<ReleasePackage> {
        Some(ReleasePackage {
            artifact: self.artifact?,
            app,
            key: self.storage_key.clone()?,
            size: self.size_bytes?.try_into().ok()?,
            sha256: self.sha256.as_deref()?.try_into().ok()?,
        })
    }
}

/// The requested publish operation used for both preflight and commit.
pub(crate) struct CreateRelease {
    pub actor: ReleaseActor,
    pub app_ref: String,
    pub body: DevReleasesCreateRequest,
    pub replay: Option<IdempotencyCtx>,
}

impl CreateRelease {
    /// Checks the tenant, organization membership and role before looking up a package.
    pub(crate) fn prepare(
        &self,
        conn: &mut PgConnection,
    ) -> Result<TxOutcome<Option<ReleasePackage>>, ReleaseError> {
        TenantTx::run_with(conn, self.actor.tenant, |conn| {
            let app = authorize_app(conn, &self.actor, &self.app_ref, false)?;
            if let Some(outcome) = existing_response(conn, self.replay.as_ref())? {
                return Ok(outcome);
            }
            self.check_request(&app)?;
            let version = load_version(conn, self.actor.tenant, app.id, self.version_id()?, false)?;
            Ok(TxOutcome::Done(version.package(app.id)))
        })
    }

    /// Writes a new release and all required effects while holding the application lock.
    pub(crate) fn commit(
        &self,
        conn: &mut PgConnection,
        verified: Option<&ReleasePackage>,
        audit: Option<&AuditLogManager>,
    ) -> Result<TxOutcome<(Uuid, DevReleasesCreateResponse)>, ReleaseError> {
        TenantTx::run_with(conn, self.actor.tenant, |conn| {
            let app = authorize_app(conn, &self.actor, &self.app_ref, true)?;
            if let Some(outcome) = existing_response(conn, self.replay.as_ref())? {
                return Ok(outcome);
            }
            let ratio = self.check_request(&app)?;
            let tenant = self.actor.tenant;
            let version_id = self.version_id()?;
            let version = load_version(conn, tenant, app.id, version_id, true)?;
            let current_package = version.package(app.id);
            let check = load_gate_inputs(conn, tenant, app.id)?;
            check_gates(
                &app,
                &version,
                &check,
                "approved",
                verified.is_some() && verified == current_package.as_ref(),
            )?;
            retire_slots(conn, tenant, &app, ratio)?;

            let slot = if ratio == 100 { "stable" } else { "candidate" };
            let now = Utc::now();
            let published = self.insert_release(conn, &app, version_id, ratio, slot)?;
            update_version(
                conn,
                tenant,
                app.id,
                version_id,
                if ratio == 100 { "online" } else { "gray" },
            )?;
            let update = advance_app(conn, &self.actor, &app, ratio)?;
            let response = DevReleasesCreateResponse {
                release: DevReleasesCreateResponseRelease {
                    release_ref: PublicIdKind::Release.encode(published.id.as_u128()),
                    version_ref: self.body.version_ref.clone(),
                    version_name: version.version_name,
                    version_code: published.version_code,
                    slot: slot.into(),
                    ratio: i64::from(ratio),
                    state: "active".into(),
                    note: self.body.note.clone(),
                    created_at: published.created_at.to_rfc3339(),
                },
                revision: update.revision,
            };
            self.write_effects(conn, &app, &published, &response, &update, now, audit)?;
            save_response(conn, self.replay.as_ref(), &response, now)?;
            tracing::debug!(tenant_id = %tenant, app_id = %app.id, %slot,
                version_code = published.version_code, revision = update.revision, "mini-app release created");
            Ok(TxOutcome::Done((app.id, response)))
        })
    }

    /// Enforces the optimistic revision and rejects invalid rollout ratios.
    fn check_request(&self, app: &AuthorizedApp) -> Result<i32, ReleaseError> {
        check_revision(self.body.expected_revision, app.revision)?;
        if !(1..=100).contains(&self.body.ratio) {
            return Err(JsonApiError::new(ErrorCode::RolloutRatioInvalid).into());
        }
        Ok(self.body.ratio as i32)
    }

    /// Accepts only version-family public references.
    fn version_id(&self) -> Result<Uuid, ReleaseError> {
        PublicIdKind::Version
            .decode(&self.body.version_ref)
            .map(Uuid::from_u128)
            .ok_or_else(|| JsonApiError::new(ErrorCode::VersionNotFound).into())
    }

    /// Mints a new release code from PostgreSQL's global sequence.
    fn insert_release(
        &self,
        conn: &mut PgConnection,
        app: &AuthorizedApp,
        version: Uuid,
        ratio: i32,
        slot: &str,
    ) -> Result<PublishedRelease, ReleaseError> {
        diesel::sql_query(
            "INSERT INTO mp_release.release (tenant_id,miniapp_id,version_id,slot,ratio,created_by,note)
             VALUES ($1,$2,$3,$4,$5,$6,$7) RETURNING id,version_code,created_at",
        )
        .bind::<SqlUuid, _>(self.actor.tenant)
        .bind::<SqlUuid, _>(app.id)
        .bind::<SqlUuid, _>(version)
        .bind::<Text, _>(slot)
        .bind::<Integer, _>(ratio)
        .bind::<BigInt, _>(self.actor.user)
        .bind::<Nullable<Text>, _>(self.body.note.as_deref())
        .get_result::<PublishedRelease>(conn)
        .map_err(|error| {
            if matches!(&error, diesel::result::Error::DatabaseError(
                diesel::result::DatabaseErrorKind::UniqueViolation, detail
            ) if detail.constraint_name() == Some("ux_release_slot")) {
                return crate::revision::revision_conflict(app.revision).into();
            }
            error.into()
        })
    }

    /// Appends the publication event, audit and downstream intents in the write transaction.
    fn write_effects(
        &self,
        conn: &mut PgConnection,
        app: &AuthorizedApp,
        published: &PublishedRelease,
        response: &DevReleasesCreateResponse,
        update: &AppUpdate,
        now: DateTime<Utc>,
        audit: Option<&AuditLogManager>,
    ) -> Result<(), ReleaseError> {
        let tenant = self.actor.tenant;
        let release = &response.release;
        let payload = json!({
            "app_id": app.app_id, "release_ref": release.release_ref, "version_ref": release.version_ref,
            "version_name": release.version_name, "version_code": release.version_code, "ratio": release.ratio,
        });
        diesel::sql_query(
            "INSERT INTO mp_release.release_event (tenant_id,miniapp_id,release_id,kind,payload,actor_id)
             VALUES ($1,$2,$3,$4,$5,$6)",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(app.id)
        .bind::<SqlUuid, _>(published.id)
        .bind::<Text, _>(if release.ratio == 100 { "full" } else { "create" })
        .bind::<Jsonb, _>(&payload)
        .bind::<BigInt, _>(self.actor.user)
        .execute(conn)?;

        let mut tx = TenantTxConn::new(conn, tenant);
        let entry = AuditEntry {
            surface: "dev".into(),
            actor_kind: "user".into(),
            actor_id: self.actor.user.to_string(),
            action: DevReleasesCreate::ID.into(),
            resource_ref: app.app_id.clone(),
            created_at: now,
            details: AuditDetails::Admin {
                request_id: self.actor.request_id,
                before: json!({"revision": app.revision, "listing": app.listing}),
                after: json!({"revision": update.revision, "listing": update.listing, "release": payload}),
            },
        };
        if let Some(audit) = audit {
            audit.write_in(&mut tx, entry)?;
        } else {
            AuditWriter.write_in(&mut tx, entry)?;
        }
        PostgresOutboxWriter.enqueue(&mut tx, IndexKind::MiniApps, app.id, SearchOp::Upsert)?;
        PostgresOutboxWriter.write_analytics(&mut tx, NewAnalyticsOutbox {
            event: "ReleaseCreated".into(),
            ts: now,
            payload: json!({"app_id": app.id, "version_code": release.version_code, "ratio": release.ratio}),
            dedup_key: Some(format!("release.created:{}", published.id)),
        })?;
        notify_developers(&mut tx, app, PUBLISHED, published.id, &payload, false)?;
        Ok(())
    }
}

/// Advances the app revision and rechecks membership at the write boundary.
fn advance_app(
    conn: &mut PgConnection,
    actor: &ReleaseActor,
    app: &AuthorizedApp,
    ratio: i32,
) -> Result<AppUpdate, ReleaseError> {
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp app SET revision=revision+1,
         listing=CASE WHEN $4=100 AND listing='unlisted' THEN 'listed' ELSE listing END
         WHERE app.tenant_id=$1 AND app.id=$2 AND EXISTS (
           SELECT 1 FROM mp_developer.developer_member member
           WHERE member.org_id=app.org_id AND member.user_id=$3
             AND member.state='active' AND member.role IN ('owner','admin')
         ) RETURNING revision,listing",
    )
    .bind::<SqlUuid, _>(actor.tenant)
    .bind::<SqlUuid, _>(app.id)
    .bind::<BigInt, _>(actor.user)
    .bind::<Integer, _>(ratio)
    .get_result::<AppUpdate>(conn)
    .optional()?
    .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied).into())
}

/// Checks authorized replays before revision, gate or object I/O.
fn existing_response<T>(
    conn: &mut PgConnection,
    ctx: Option<&IdempotencyCtx>,
) -> Result<Option<TxOutcome<T>>, ReleaseError> {
    let Some(ctx) = ctx else {
        return Ok(None);
    };
    Ok(store::find(conn, &ctx.key, Utc::now())?.map(|stored| {
        if stored.request_hash == ctx.request_hash {
            TxOutcome::Replay(stored)
        } else {
            TxOutcome::Conflict
        }
    }))
}

/// Stores the successful response in the same transaction as the domain write.
fn save_response<T: serde::Serialize>(
    conn: &mut PgConnection,
    ctx: Option<&IdempotencyCtx>,
    response: &T,
    now: DateTime<Utc>,
) -> Result<(), ReleaseError> {
    if let Some(ctx) = ctx {
        let envelope = tx::success_envelope(&ctx.message, response)?;
        if store::insert(
            conn,
            &ctx.key,
            &ctx.request_hash,
            tx::SUCCESS_STATUS,
            &envelope,
            now,
        )? == store::InsertOutcome::Conflict
        {
            return Err(JsonApiError::new(ErrorCode::RequestConflict).into());
        }
    }
    Ok(())
}

/// Resolves a canonical public reference against the authenticated tenant and exact owning organization.
fn authorize_app(
    conn: &mut PgConnection,
    actor: &ReleaseActor,
    app_ref: &str,
    lock: bool,
) -> Result<AuthorizedApp, ReleaseError> {
    let app = member_app(conn, actor, app_ref, lock)?;
    if !matches!(app.role.as_str(), "owner" | "admin") {
        return Err(JsonApiError::new(ErrorCode::PermissionDenied).into());
    }
    Ok(app)
}

/// Looks up a member's application without enforcing a mutation role.
fn member_app(
    conn: &mut PgConnection,
    actor: &ReleaseActor,
    app_ref: &str,
    lock: bool,
) -> Result<AuthorizedApp, ReleaseError> {
    let alias = (!app_ref.starts_with("mp_app_")).then_some(app_ref);
    let locking = if lock { " FOR UPDATE OF app" } else { "" };
    diesel::sql_query(format!(
        "SELECT app.id, app.org_id, app.app_id, app.state, app.listing, app.revision,
                app.capabilities, app.approved_scopes, app.min_dimina_version,
                member.role, org.state AS org_state, tenant.status AS tenant_state
           FROM mp_miniapp.miniapp app
           JOIN public.tenants tenant ON tenant.id=app.tenant_id
           JOIN mp_developer.developer_org org ON org.id=app.org_id AND org.tenant_id=app.tenant_id
           JOIN mp_developer.developer_member member ON member.org_id=org.id
                AND member.user_id=$4 AND member.state='active'
          WHERE app.tenant_id=$1 AND (app.app_id=$2 OR app.app_alias=$3)
            AND app.state <> 'tombstoned'
          ORDER BY (app.app_id=$2) DESC LIMIT 1{locking}"
    ))
    .bind::<SqlUuid, _>(actor.tenant)
    .bind::<Text, _>(app_ref)
    .bind::<Nullable<Text>, _>(alias)
    .bind::<BigInt, _>(actor.user)
    .get_result::<AuthorizedApp>(conn)
    .optional()?
    .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound).into())
}

#[derive(QueryableByName)]
struct PublishedRelease {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = BigInt)]
    version_code: i64,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

#[derive(QueryableByName)]
struct AppUpdate {
    #[diesel(sql_type = BigInt)]
    revision: i64,
    #[diesel(sql_type = Text)]
    listing: String,
}

#[derive(QueryableByName)]
struct GateInputs {
    #[diesel(sql_type = Bool)]
    bound: bool,
    #[diesel(sql_type = Bool)]
    within_quota: bool,
}

/// Loads the version only by its authenticated app and tenant, optionally under a write lock.
fn load_version(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    version: Uuid,
    lock: bool,
) -> Result<VersionForRelease, ReleaseError> {
    let locking = if lock { " FOR UPDATE OF version" } else { "" };
    diesel::sql_query(format!(
        "SELECT version.version_name, version.state, version.declared_capabilities, version.declared_scopes,
                artifact.id AS artifact, artifact.storage_key, artifact.size_bytes, artifact.sha256
           FROM mp_miniapp.miniapp_version version
           LEFT JOIN mp_miniapp.package_artifact artifact ON artifact.id=version.package_id
                AND artifact.tenant_id=version.tenant_id AND artifact.miniapp_id=version.miniapp_id
          WHERE version.tenant_id=$1 AND version.miniapp_id=$2 AND version.id=$3{locking}",
    ))
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(version)
    .get_result::<VersionForRelease>(conn)
    .optional()?
    .ok_or_else(|| JsonApiError::new(ErrorCode::VersionNotFound).into())
}

/// Reads the app's approved binding and current tenant storage quota.
fn load_gate_inputs(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
) -> Result<GateInputs, ReleaseError> {
    Ok(diesel::sql_query(
        "SELECT EXISTS (SELECT 1 FROM mp_release.miniapp_host_binding
                           WHERE tenant_id=$1 AND miniapp_id=$2 AND state='approved') AS bound,
                COALESCE(mp_release.storage_quota_allows($1),false) AS within_quota",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .get_result::<GateInputs>(conn)?)
}

/// Aggregates every failed gate and gives missing host approval its catalog error code.
fn check_gates(
    app: &AuthorizedApp,
    version: &VersionForRelease,
    inputs: &GateInputs,
    expected_version_state: &str,
    verified_package: bool,
) -> Result<(), JsonApiError> {
    let requested_capabilities_fit = version.declared_capabilities.iter().all(|capability| {
        app.capabilities.as_array().is_some_and(|values| {
            values
                .iter()
                .any(|value| value.as_str() == Some(capability))
        })
    });
    let requested_scopes_fit = version
        .declared_scopes
        .iter()
        .all(|scope| app.approved_scopes.contains(scope));
    let gates = [
        (
            "version_approved",
            version.state == expected_version_state,
            "version is not eligible for this release action",
        ),
        (
            "host_binding",
            inputs.bound,
            "an approved host binding is required",
        ),
        (
            "listing_allowed",
            !matches!(app.listing.as_str(), "tenant_offline" | "platform_offline"),
            "app is force-offline",
        ),
        (
            "tenant_active",
            app.tenant_state.as_deref() == Some("active")
                && app.org_state == "active"
                && app.state == "active",
            "tenant, organization and app must be active",
        ),
        (
            "capabilities_approved",
            requested_capabilities_fit && requested_scopes_fit,
            "capabilities and scopes must be approved",
        ),
        (
            "min_dimina",
            app.min_dimina_version
                .as_deref()
                .is_none_or(|version| DiminaVersion::parse(version).is_ok()),
            "invalid minimum Dimina version",
        ),
        (
            "package_integrity",
            verified_package,
            "package length or digest could not be verified",
        ),
        (
            "quota",
            inputs.within_quota,
            "tenant storage quota is unavailable or exceeded",
        ),
    ];
    let failed: Vec<_> = gates
        .into_iter()
        .filter(|(_, passed, _)| !passed)
        .map(|(gate, _, detail)| json!({"gate": gate, "detail": detail}))
        .collect();
    if failed.is_empty() {
        return Ok(());
    }
    let code = if inputs.bound {
        ErrorCode::ReleaseGateFailed
    } else {
        ErrorCode::MiniAppHostNotBound
    };
    Err(JsonApiError::new(code).with_details(json!({"gates": failed})))
}

#[derive(QueryableByName)]
struct ActiveSlot {
    #[diesel(sql_type = Text)]
    slot: String,
    #[diesel(sql_type = Integer)]
    ratio: i32,
}

/// Supersedes only the outgoing slots, preserving the current stable slot during grey release.
fn retire_slots(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: &AuthorizedApp,
    ratio: i32,
) -> Result<(), ReleaseError> {
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp_version version SET state='superseded',revision=revision+1
          WHERE version.tenant_id=$1 AND version.miniapp_id=$2 AND EXISTS (
            SELECT 1 FROM mp_release.release release
             WHERE release.tenant_id=$1 AND release.miniapp_id=$2 AND release.version_id=version.id
               AND release.state='active' AND ($3=100 OR release.slot='candidate')
          )",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app.id)
    .bind::<Integer, _>(ratio)
    .execute(conn)?;

    let retired = diesel::sql_query(
        "UPDATE mp_release.release SET state='superseded'
          WHERE tenant_id=$1 AND miniapp_id=$2 AND state='active' AND ($3=100 OR slot='candidate')
          RETURNING slot,ratio",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app.id)
    .bind::<Integer, _>(ratio)
    .load::<ActiveSlot>(conn)?;
    if ratio != 100
        && retired
            .iter()
            .any(|release| release.slot == "candidate" && release.ratio > ratio)
    {
        return Err(JsonApiError::new(ErrorCode::RolloutRatioInvalid).into());
    }
    Ok(())
}

/// Sets the newly published version state and advances its revision.
fn update_version(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    version: Uuid,
    state: &str,
) -> Result<(), ReleaseError> {
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp_version SET state=$4,revision=revision+1
          WHERE tenant_id=$1 AND miniapp_id=$2 AND id=$3",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(version)
    .bind::<Text, _>(state)
    .execute(conn)?;
    Ok(())
}

#[derive(QueryableByName)]
struct WebhookClient {
    #[diesel(sql_type = Text)]
    client_id: String,
}

/// Queues subscribed webhooks and inbox entries for the applicable organization members.
fn notify_developers(
    tx: &mut TenantTxConn<'_>,
    app: &AuthorizedApp,
    kind: &str,
    event: Uuid,
    payload: &Value,
    admins_only: bool,
) -> Result<(), ReleaseError> {
    let tenant = tx.tenant_id();
    enqueue_release_webhooks(tx, app.id, kind, event, payload)?;
    diesel::sql_query(
        "INSERT INTO mp_notify.inbox_item (tenant_id,surface,recipient_user_id,kind,title_key,params)
         SELECT $1,'dev',member.user_id,$3,$3,$4 FROM mp_developer.developer_member member
          JOIN public.users account ON account.id=member.user_id AND account.tenant_id=$1
         WHERE member.org_id=$2 AND member.state='active' AND account.is_active AND account.deleted_at IS NULL
           AND (NOT $5 OR member.role IN ('owner','admin'))",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app.org_id)
    .bind::<Text, _>(kind)
    .bind::<Jsonb, _>(payload)
    .bind::<Bool, _>(admins_only)
    .execute(tx.connection())?;
    Ok(())
}

/// Queues the event for the app's subscribed webhook clients.
fn enqueue_release_webhooks(
    tx: &mut TenantTxConn<'_>,
    app: Uuid,
    kind: &str,
    event: Uuid,
    payload: &Value,
) -> Result<(), ReleaseError> {
    let tenant = tx.tenant_id();
    let clients = diesel::sql_query(
        "SELECT client_id FROM mp_auth.oauth_client WHERE tenant_id=$1 AND miniapp_id=$2
            AND webhook_disabled_at IS NULL AND webhook_url IS NOT NULL AND $3=ANY(webhook_events)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<Text, _>(kind)
    .load::<WebhookClient>(tx.connection())?;
    for client in clients {
        let event_id = Uuid::new_v5(&event, client.client_id.as_bytes());
        PostgresOutboxWriter.write_webhook(
            tx,
            NewWebhookOutbox {
                client_id: client.client_id,
                event: kind.into(),
                event_id,
                payload: payload.clone(),
            },
        )?;
    }
    Ok(())
}
