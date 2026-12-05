//! Candidate rollout without reallocating its release identity or version code.

use mp_contract::{
    DevReleasesRollout, DevReleasesRolloutResponse, DevReleasesRolloutResponseRelease,
};

use super::*;

/// Raises the percentage of a developer's active candidate.
pub(crate) struct RolloutRelease {
    pub actor: ReleaseActor,
    pub release_ref: String,
    pub ratio: i64,
    pub replay: Option<IdempotencyCtx>,
}

#[derive(QueryableByName)]
struct Candidate {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    version_id: Uuid,
    #[diesel(sql_type = BigInt)]
    version_code: i64,
    #[diesel(sql_type = Text)]
    slot: String,
    #[diesel(sql_type = Integer)]
    ratio: i32,
    #[diesel(sql_type = Text)]
    state: String,
    #[diesel(sql_type = Nullable<Text>)]
    note: Option<String>,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

#[derive(QueryableByName)]
struct AppReference {
    #[diesel(sql_type = Text)]
    app_id: String,
}

impl RolloutRelease {
    /// Resolves and authorizes the target package before storage I/O.
    pub(crate) fn prepare(
        &self,
        conn: &mut PgConnection,
    ) -> Result<TxOutcome<Option<ReleasePackage>>, ReleaseError> {
        TenantTx::run_with(conn, self.actor.tenant, |conn| {
            let id = self.release_id()?;
            let app = self.resolve_app(conn, id, false)?;
            if let Some(replay) = existing_response(conn, self.replay.as_ref())? {
                return Ok(replay);
            }
            let candidate = load_candidate(conn, self.actor.tenant, app.id, id)?;
            self.check_ratio(&candidate)?;
            let version =
                load_version(conn, self.actor.tenant, app.id, candidate.version_id, false)?;
            Ok(TxOutcome::Done(version.package(app.id)))
        })
    }

    /// Serializes rollout behind the application lock and atomically records effects.
    pub(crate) fn commit(
        &self,
        conn: &mut PgConnection,
        verified: Option<&ReleasePackage>,
        audit: Option<&AuditLogManager>,
    ) -> Result<TxOutcome<(Option<Uuid>, DevReleasesRolloutResponse)>, ReleaseError> {
        let tenant = self.actor.tenant;
        TenantTx::run_with(conn, tenant, |conn| {
            let id = self.release_id()?;
            let app = self.resolve_app(conn, id, true)?;
            if let Some(replay) = existing_response(conn, self.replay.as_ref())? {
                return Ok(replay);
            }
            let target = load_candidate(conn, tenant, app.id, id)?;
            let version = load_version(conn, tenant, app.id, target.version_id, true)?;
            let ratio = self.check_ratio(&target)?;
            let inputs = load_gate_inputs(conn, tenant, app.id)?;
            let package = version.package(app.id);
            check_gates(
                &app,
                &version,
                &inputs,
                "gray",
                verified.is_some() && verified == package.as_ref(),
            )?;
            let now = Utc::now();

            if ratio == target.ratio {
                let response = rollout_response(target, version.version_name, app.revision);
                save_response(conn, self.replay.as_ref(), &response, now)?;
                return Ok(TxOutcome::Done((None, response)));
            }

            if ratio == 100 {
                supersede_stable(conn, tenant, app.id)?;
                update_version(conn, tenant, app.id, target.version_id, "online")?;
            }
            let written = update_candidate(conn, tenant, app.id, id, ratio)?;
            let updated = advance_app(conn, &self.actor, &app, ratio)?;
            let response = rollout_response(written, version.version_name, updated.revision);
            self.record_effects(conn, &app, &target, &response, now, audit)?;
            save_response(conn, self.replay.as_ref(), &response, now)?;
            tracing::debug!(tenant_id = %tenant, app_id = %app.id, ratio, version_code = target.version_code, "mini-app rollout changed");
            Ok(TxOutcome::Done((Some(app.id), response)))
        })
    }

    /// Accepts only the platform's public release reference format.
    fn release_id(&self) -> Result<Uuid, ReleaseError> {
        PublicIdKind::Release
            .decode(&self.release_ref)
            .map(Uuid::from_u128)
            .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound).into())
    }

    /// Looks up the release's application within the bound tenant and verifies write membership.
    fn resolve_app(
        &self,
        conn: &mut PgConnection,
        release: Uuid,
        lock: bool,
    ) -> Result<AuthorizedApp, ReleaseError> {
        let source = diesel::sql_query(
            "SELECT a.app_id FROM mp_release.release r JOIN mp_miniapp.miniapp a
                 ON a.tenant_id=r.tenant_id AND a.id=r.miniapp_id WHERE r.tenant_id=$1 AND r.id=$2",
        )
        .bind::<SqlUuid, _>(self.actor.tenant)
        .bind::<SqlUuid, _>(release)
        .get_result::<AppReference>(conn)
        .optional()?
        .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound))?;
        authorize_app(conn, &self.actor, &source.app_id, lock)
    }

    /// Requires an active candidate and a monotonic percentage in range.
    fn check_ratio(&self, candidate: &Candidate) -> Result<i32, ReleaseError> {
        if candidate.slot != "candidate"
            || candidate.state != "active"
            || !(1..=100).contains(&self.ratio)
            || self.ratio < i64::from(candidate.ratio)
        {
            return Err(JsonApiError::new(ErrorCode::RolloutRatioInvalid).into());
        }
        Ok(self.ratio as i32)
    }

    /// Commits activity records, reconciliation intents and the promotion webhook.
    fn record_effects(
        &self,
        conn: &mut PgConnection,
        app: &AuthorizedApp,
        previous: &Candidate,
        response: &DevReleasesRolloutResponse,
        now: DateTime<Utc>,
        audit: Option<&AuditLogManager>,
    ) -> Result<(), ReleaseError> {
        let release = &response.release;
        let full = release.ratio == 100;
        let tenant = self.actor.tenant;
        let payload = json!({
            "app_id": app.app_id, "release_ref": release.release_ref, "version_ref": release.version_ref,
            "version_name": release.version_name, "version_code": release.version_code,
            "from": previous.ratio, "to": release.ratio, "ratio": release.ratio,
        });
        diesel::sql_query(
            "INSERT INTO mp_release.release_event (tenant_id,miniapp_id,release_id,kind,payload,actor_id)
             VALUES ($1,$2,$3,$4,$5,$6)",
        )
        .bind::<SqlUuid, _>(tenant).bind::<SqlUuid, _>(app.id).bind::<SqlUuid, _>(previous.id)
        .bind::<Text, _>(if full { "full" } else { "rollout" }).bind::<Jsonb, _>(&payload)
        .bind::<BigInt, _>(self.actor.user).execute(conn)?;
        let mut tx = TenantTxConn::new(conn, tenant);
        let entry = AuditEntry {
            surface: "dev".into(),
            actor_kind: "user".into(),
            actor_id: self.actor.user.to_string(),
            action: DevReleasesRollout::ID.into(),
            resource_ref: app.app_id.clone(),
            created_at: now,
            details: AuditDetails::Admin {
                request_id: self.actor.request_id,
                before: json!({"slot":previous.slot,"ratio":previous.ratio,"revision":app.revision}),
                after: json!({"release":payload,"slot":release.slot,"revision":response.revision}),
            },
        };
        if let Some(audit) = audit {
            audit.write_in(&mut tx, entry)?;
        } else {
            AuditWriter.write_in(&mut tx, entry)?;
        }
        let event = Uuid::now_v7();
        PostgresOutboxWriter.write_analytics(&mut tx, NewAnalyticsOutbox {
            event: "ReleaseRollout".into(), ts: now,
            payload: json!({"app_id":app.id,"version_code":release.version_code,"ratio":release.ratio}),
            dedup_key: Some(format!("release.rollout:{event}")),
        })?;
        if full {
            PostgresOutboxWriter.enqueue(&mut tx, IndexKind::MiniApps, app.id, SearchOp::Upsert)?;
            enqueue_release_webhooks(&mut tx, app.id, PUBLISHED, event, &payload)?;
        }
        Ok(())
    }
}

/// Reads a release without escaping the authorized application and tenant.
fn load_candidate(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    release: Uuid,
) -> Result<Candidate, ReleaseError> {
    diesel::sql_query(
        "SELECT id,version_id,version_code,slot,ratio,state,note,created_at
         FROM mp_release.release WHERE tenant_id=$1 AND miniapp_id=$2 AND id=$3",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(release)
    .get_result(conn)
    .optional()?
    .ok_or_else(|| JsonApiError::new(ErrorCode::MiniAppNotFound).into())
}

/// Retires the previous stable version and release before the candidate enters its slot.
fn supersede_stable(conn: &mut PgConnection, tenant: Uuid, app: Uuid) -> Result<(), ReleaseError> {
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp_version v SET state='superseded',revision=revision+1
           WHERE v.tenant_id=$1 AND v.miniapp_id=$2 AND EXISTS (
               SELECT 1 FROM mp_release.release r WHERE r.tenant_id=$1 AND r.miniapp_id=$2
                  AND r.version_id=v.id AND r.slot='stable' AND r.state='active'
           )",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_release.release SET state='superseded'
           WHERE tenant_id=$1 AND miniapp_id=$2 AND slot='stable' AND state='active'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .execute(conn)?;
    Ok(())
}

/// Updates the candidate in place and preserves the allocated version code and release ID.
fn update_candidate(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    id: Uuid,
    ratio: i32,
) -> Result<Candidate, ReleaseError> {
    diesel::sql_query(
        "UPDATE mp_release.release SET ratio=$4,slot=CASE WHEN $4=100 THEN 'stable' ELSE slot END
           WHERE tenant_id=$1 AND miniapp_id=$2 AND id=$3 AND state='active' AND slot='candidate'
             AND ratio<$4
           RETURNING id,version_id,version_code,slot,ratio,state,note,created_at",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(id)
    .bind::<Integer, _>(ratio)
    .get_result(conn)
    .optional()?
    .ok_or_else(|| JsonApiError::new(ErrorCode::RolloutRatioInvalid).into())
}

/// Projects a release record to the console's rollout response.
fn rollout_response(
    candidate: Candidate,
    version_name: String,
    revision: i64,
) -> DevReleasesRolloutResponse {
    DevReleasesRolloutResponse {
        release: DevReleasesRolloutResponseRelease {
            release_ref: PublicIdKind::Release.encode(candidate.id.as_u128()),
            version_ref: PublicIdKind::Version.encode(candidate.version_id.as_u128()),
            version_name,
            version_code: candidate.version_code,
            slot: candidate.slot,
            ratio: i64::from(candidate.ratio),
            state: candidate.state,
            note: candidate.note,
            created_at: candidate.created_at.to_rfc3339(),
        },
        revision,
    }
}
