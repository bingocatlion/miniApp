//! Restores an approved historical package using a newly allocated stable release.

use mp_contract::{
    DevReleasesRollback, DevReleasesRollbackResponse, DevReleasesRollbackResponseRelease,
};

use super::*;

const ROLLED_BACK: &str = "release.rolled_back";

/// An organization administrator's rollback of an active release.
pub(crate) struct RollbackRelease {
    pub actor: ReleaseActor,
    pub app_ref: String,
    pub to_version_ref: Option<String>,
    pub replay: Option<IdempotencyCtx>,
}

#[derive(QueryableByName)]
struct ActiveRelease {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = SqlUuid)]
    version_id: Uuid,
    #[diesel(sql_type = BigInt)]
    version_code: i64,
    #[diesel(sql_type = Text)]
    slot: String,
}

#[derive(QueryableByName)]
struct TargetVersion {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

impl RollbackRelease {
    /// Finds the authorized rollback package before performing object I/O.
    pub(crate) fn prepare(
        &self,
        conn: &mut PgConnection,
    ) -> Result<TxOutcome<Option<ReleasePackage>>, ReleaseError> {
        let tenant = self.actor.tenant;
        TenantTx::run_with(conn, tenant, |conn| {
            let app = authorize_app(conn, &self.actor, &self.app_ref, false)?;
            if let Some(replay) = existing_response(conn, self.replay.as_ref())? {
                return Ok(replay);
            }
            let active = active_releases(conn, tenant, app.id)?;
            let target = self.choose_target(conn, app.id, &active)?;
            let version = load_version(conn, tenant, app.id, target, false)?;
            if !eligible(&version) {
                return Err(no_target());
            }
            Ok(TxOutcome::Done(version.package(app.id)))
        })
    }

    /// Revalidates the chosen target and writes a new stable release under the app lock.
    pub(crate) fn commit(
        &self,
        conn: &mut PgConnection,
        verified: Option<&ReleasePackage>,
        audit: Option<&AuditLogManager>,
    ) -> Result<TxOutcome<(Uuid, DevReleasesRollbackResponse)>, ReleaseError> {
        let tenant = self.actor.tenant;
        TenantTx::run_with(conn, tenant, |conn| {
            let app = authorize_app(conn, &self.actor, &self.app_ref, true)?;
            if let Some(replay) = existing_response(conn, self.replay.as_ref())? {
                return Ok(replay);
            }
            let active = active_releases(conn, tenant, app.id)?;
            let source = active
                .iter()
                .find(|release| release.slot == "candidate")
                .or_else(|| active.first())
                .ok_or_else(no_target)?;
            let target = self.choose_target(conn, app.id, &active)?;
            let version = load_version(conn, tenant, app.id, target, true)?;
            if !eligible(&version) {
                return Err(no_target());
            }
            check_rollback_gates(
                &app,
                verified.is_some() && verified == version.package(app.id).as_ref(),
            )?;
            retire_for_rollback(conn, tenant, app.id, target)?;
            let release = insert_rollback(conn, &self.actor, app.id, target, source.id)?;
            if active
                .iter()
                .any(|old| old.version_code >= release.version_code)
            {
                return Err(rollback_rejected([(
                    "version_code",
                    "new version code must exceed the active releases",
                )])
                .into());
            }
            update_version(conn, tenant, app.id, target, "online")?;
            let updated = advance_app(conn, &self.actor, &app, 100)?;
            let now = Utc::now();
            let response = DevReleasesRollbackResponse {
                release: DevReleasesRollbackResponseRelease {
                    release_ref: PublicIdKind::Release.encode(release.id.as_u128()),
                    version_ref: PublicIdKind::Version.encode(target.as_u128()),
                    version_name: version.version_name,
                    version_code: release.version_code,
                    slot: "stable".into(),
                    ratio: 100,
                    state: "active".into(),
                    note: None,
                    created_at: release.created_at.to_rfc3339(),
                },
                revision: updated.revision,
            };
            self.record_effects(conn, &app, source.id, release.id, &response, now, audit)?;
            save_response(conn, self.replay.as_ref(), &response, now)?;
            tracing::debug!(tenant_id = %tenant, app_id = %app.id, version_code = release.version_code,
                revision = response.revision, "mini-app release rolled back");
            Ok(TxOutcome::Done((app.id, response)))
        })
    }

    /// Selects an eligible explicit target or the prior stable package in release history.
    fn choose_target(
        &self,
        conn: &mut PgConnection,
        app: Uuid,
        active: &[ActiveRelease],
    ) -> Result<Uuid, ReleaseError> {
        if active.is_empty() {
            return Err(no_target());
        }
        let tenant = self.actor.tenant;
        if let Some(reference) = self.to_version_ref.as_deref() {
            let target = PublicIdKind::Version
                .decode(reference)
                .map(Uuid::from_u128)
                .ok_or_else(no_target)?;
            return diesel::sql_query(
                "SELECT id FROM mp_miniapp.miniapp_version WHERE tenant_id=$1 AND miniapp_id=$2 AND id=$3
                  AND state IN ('superseded','online')",
            )
            .bind::<SqlUuid, _>(tenant).bind::<SqlUuid, _>(app).bind::<SqlUuid, _>(target)
            .get_result::<TargetVersion>(conn).optional()?.map(|row| row.id).ok_or_else(no_target);
        }
        if active.iter().any(|release| release.slot == "candidate") {
            return active
                .iter()
                .find(|release| release.slot == "stable")
                .map(|release| release.version_id)
                .ok_or_else(no_target);
        }
        diesel::sql_query(
            "SELECT v.id FROM mp_release.release r JOIN mp_miniapp.miniapp_version v
               ON v.tenant_id=r.tenant_id AND v.miniapp_id=r.miniapp_id AND v.id=r.version_id
             WHERE r.tenant_id=$1 AND r.miniapp_id=$2 AND r.slot='stable' AND r.state='superseded'
               AND v.state IN ('superseded','online')
             ORDER BY r.created_at DESC,r.id DESC LIMIT 1",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(app)
        .get_result::<TargetVersion>(conn)
        .optional()?
        .map(|row| row.id)
        .ok_or_else(no_target)
    }

    /// Records the rollback and its downstream work in the mutation transaction.
    fn record_effects(
        &self,
        conn: &mut PgConnection,
        app: &AuthorizedApp,
        source: Uuid,
        release_id: Uuid,
        response: &DevReleasesRollbackResponse,
        now: DateTime<Utc>,
        audit: Option<&AuditLogManager>,
    ) -> Result<(), ReleaseError> {
        let tenant = self.actor.tenant;
        let release = &response.release;
        let payload = json!({
            "app_id": app.app_id, "from_release": PublicIdKind::Release.encode(source.as_u128()),
            "release_ref": release.release_ref, "to_version": release.version_ref,
            "version_name": release.version_name, "new_version_code": release.version_code,
        });
        diesel::sql_query(
            "INSERT INTO mp_release.release_event (tenant_id,miniapp_id,release_id,kind,payload,actor_id)
             VALUES ($1,$2,$3,'rollback',$4,$5)",
        )
        .bind::<SqlUuid, _>(tenant).bind::<SqlUuid, _>(app.id).bind::<SqlUuid, _>(release_id)
        .bind::<Jsonb, _>(&payload).bind::<BigInt, _>(self.actor.user).execute(conn)?;
        let mut tx = TenantTxConn::new(conn, tenant);
        let entry = AuditEntry {
            surface: "dev".into(),
            actor_kind: "user".into(),
            actor_id: self.actor.user.to_string(),
            action: DevReleasesRollback::ID.into(),
            resource_ref: app.app_id.clone(),
            created_at: now,
            details: AuditDetails::Admin {
                request_id: self.actor.request_id,
                before: json!({"revision":app.revision,"listing":app.listing}),
                after: json!({"revision":response.revision,"release":payload}),
            },
        };
        if let Some(audit) = audit {
            audit.write_in(&mut tx, entry)?;
        } else {
            AuditWriter.write_in(&mut tx, entry)?;
        }
        PostgresOutboxWriter.enqueue(&mut tx, IndexKind::MiniApps, app.id, SearchOp::Upsert)?;
        PostgresOutboxWriter.write_analytics(
            &mut tx,
            NewAnalyticsOutbox {
                event: "ReleaseRolledBack".into(),
                ts: now,
                payload: json!({"app_id":app.id,"version_code":release.version_code,"ratio":100}),
                dedup_key: Some(format!("release.rollback:{release_id}")),
            },
        )?;
        notify_developers(&mut tx, app, ROLLED_BACK, release_id, &payload, false)?;
        notify_tenant_admins(&mut tx, &payload)?;
        Ok(())
    }
}

/// Only a version that is currently or formerly stable is eligible for rollback.
fn eligible(target: &VersionForRelease) -> bool {
    matches!(target.state.as_str(), "online" | "superseded")
}

/// Returns the same gate result for absent, ineligible and out-of-scope targets.
fn no_target() -> ReleaseError {
    rollback_rejected([("rollback_target", "no eligible rollback version")]).into()
}

/// Reports the failed rollback gates in the standard release error envelope.
fn rollback_rejected(
    gates: impl IntoIterator<Item = (&'static str, &'static str)>,
) -> JsonApiError {
    let gates: Vec<_> = gates
        .into_iter()
        .map(|(gate, detail)| json!({"gate":gate,"detail":detail}))
        .collect();
    JsonApiError::new(ErrorCode::ReleaseGateFailed).with_details(json!({"gates":gates}))
}

/// Checks the stop-loss operation's package, listing and tenant state gates.
fn check_rollback_gates(app: &AuthorizedApp, verified: bool) -> Result<(), JsonApiError> {
    let gates = [
        (
            "package_integrity",
            verified,
            "package length or digest could not be verified",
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
    ];
    if gates.iter().all(|(_, passed, _)| *passed) {
        return Ok(());
    }
    Err(rollback_rejected(
        gates
            .into_iter()
            .filter(|(_, passed, _)| !passed)
            .map(|(gate, _, detail)| (gate, detail)),
    ))
}

/// Lists current release slots for the already authorized app.
fn active_releases(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
) -> Result<Vec<ActiveRelease>, ReleaseError> {
    Ok(diesel::sql_query(
        "SELECT id,version_id,version_code,slot FROM mp_release.release
          WHERE tenant_id=$1 AND miniapp_id=$2 AND state='active'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .load(conn)?)
}

/// Exits the old slots and preserves an existing stable target version for grey withdrawal.
fn retire_for_rollback(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    target: Uuid,
) -> Result<(), ReleaseError> {
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp_version v SET state='rolled_back',revision=revision+1
          WHERE v.tenant_id=$1 AND v.miniapp_id=$2 AND v.id<>$3 AND EXISTS (
            SELECT 1 FROM mp_release.release r
             WHERE r.tenant_id=$1 AND r.miniapp_id=$2 AND r.version_id=v.id AND r.state='active'
          )",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(target)
    .execute(conn)?;
    diesel::sql_query(
        "UPDATE mp_release.release SET state=CASE WHEN slot='stable' AND version_id=$3 THEN 'superseded' ELSE 'rolled_back' END
          WHERE tenant_id=$1 AND miniapp_id=$2 AND state='active'",
    )
    .bind::<SqlUuid,_>(tenant).bind::<SqlUuid,_>(app).bind::<SqlUuid,_>(target).execute(conn)?;
    Ok(())
}

/// Allocates the replacement stable release and associates it with its rollback source.
fn insert_rollback(
    conn: &mut PgConnection,
    actor: &ReleaseActor,
    app: Uuid,
    target: Uuid,
    source: Uuid,
) -> Result<PublishedRelease, ReleaseError> {
    Ok(diesel::sql_query(
        "INSERT INTO mp_release.release (tenant_id,miniapp_id,version_id,slot,ratio,created_by,rolled_back_from)
         VALUES ($1,$2,$3,'stable',100,$4,$5) RETURNING id,version_code,created_at",
    )
    .bind::<SqlUuid,_>(actor.tenant).bind::<SqlUuid,_>(app).bind::<SqlUuid,_>(target)
    .bind::<BigInt,_>(actor.user).bind::<SqlUuid,_>(source).get_result(conn)?)
}

/// Queues the tenant-admin inbox notice using the current scoped Casbin role memberships.
fn notify_tenant_admins(tx: &mut TenantTxConn<'_>, payload: &Value) -> Result<(), ReleaseError> {
    let tenant = tx.tenant_id();
    diesel::sql_query(
        "INSERT INTO mp_notify.inbox_item (tenant_id,surface,recipient_user_id,kind,title_key,params)
         SELECT $1,'tenant',u.id,$2,$2,$3 FROM public.users u
         WHERE u.tenant_id=$1 AND u.is_active AND u.deleted_at IS NULL
           AND EXISTS (SELECT 1 FROM public.casbin_rule r WHERE r.ptype='g'
             AND r.v0='u:' || u.id::text AND r.v1='tenant_admin' AND r.v2=$1::text)",
    )
    .bind::<SqlUuid,_>(tenant).bind::<Text,_>(ROLLED_BACK)
    .bind::<Jsonb,_>(payload).execute(tx.connection())?;
    Ok(())
}
