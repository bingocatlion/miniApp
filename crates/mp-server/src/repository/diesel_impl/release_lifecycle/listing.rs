//! Organization-authorized listing changes and their transactional effects.

use mp_contract::{DevAppsDelist, DevAppsDelistResponse};

use super::*;

const LISTING_CHANGED: &str = "app.listing_changed";

/// A developer's request to remove their own mini-app from distribution.
pub(crate) struct DelistRelease {
    pub actor: ReleaseActor,
    pub app_ref: String,
    pub reason: String,
    pub replay: Option<IdempotencyCtx>,
}

impl DelistRelease {
    /// Records a delist event and preserves the release slots for later relisting.
    pub(crate) fn commit(
        &self,
        conn: &mut PgConnection,
        audit: Option<&AuditLogManager>,
    ) -> Result<TxOutcome<(Uuid, DevAppsDelistResponse)>, ReleaseError> {
        let tenant = self.actor.tenant;
        TenantTx::run_with(conn, tenant, |conn| {
            let app = authorize_app(conn, &self.actor, &self.app_ref, true)?;
            if let Some(replay) = existing_response(conn, self.replay.as_ref())? {
                return Ok(replay);
            }
            let reason = self.reason.trim();
            if reason.is_empty() {
                return Err(JsonApiError::invalid_fields(&[("reason", "required")]).into());
            }
            if app.listing != "listed" {
                return Err(JsonApiError::new(ErrorCode::ReleaseGateFailed)
                    .with_details(json!({
                        "gates": [{"gate": "listing_allowed", "detail": "only listed apps can be delisted"}],
                        "listing": app.listing,
                    }))
                    .into());
            }

            set_active_versions_offline(conn, tenant, app.id)?;
            let update = self.update_listing(conn, app.id, reason)?;
            let now = Utc::now();
            let payload =
                json!({"app_id": app.app_id, "listing": update.listing, "reason": reason});
            let event = record_delisting(conn, tenant, app.id, self.actor.user, &payload)?;
            let event_ref = event.id.to_string();
            let response = DevAppsDelistResponse {
                listing: update.listing,
                revision: update.revision,
                event_ref,
            };
            let mut tx = TenantTxConn::new(conn, tenant);
            self.write_listing_effects(&mut tx, &app, &response, &payload, now, audit)?;
            save_response(conn, self.replay.as_ref(), &response, now)?;
            tracing::debug!(tenant_id = %tenant, app_id = %app.id, revision = response.revision, "mini-app delisted");
            Ok(TxOutcome::Done((app.id, response)))
        })
    }

    /// Writes the transition only while the developer still belongs to the owning organization.
    fn update_listing(
        &self,
        conn: &mut PgConnection,
        app: Uuid,
        reason: &str,
    ) -> Result<AppUpdate, ReleaseError> {
        diesel::sql_query(
            "UPDATE mp_miniapp.miniapp app SET listing='delisted',listing_reason=$4,revision=revision+1
             WHERE app.tenant_id=$1 AND app.id=$2 AND app.listing='listed' AND EXISTS (
                SELECT 1 FROM mp_developer.developer_member member
                 WHERE member.org_id=app.org_id AND member.user_id=$3
                   AND member.state='active' AND member.role IN ('owner','admin')
             ) RETURNING revision,listing",
        )
        .bind::<SqlUuid, _>(self.actor.tenant)
        .bind::<SqlUuid, _>(app)
        .bind::<BigInt, _>(self.actor.user)
        .bind::<Text, _>(reason)
        .get_result::<AppUpdate>(conn)
        .optional()?
        .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied).into())
    }

    /// Records the audit, search, analytics and notification effects under the same tenant transaction.
    fn write_listing_effects(
        &self,
        tx: &mut TenantTxConn<'_>,
        app: &AuthorizedApp,
        response: &DevAppsDelistResponse,
        payload: &Value,
        now: DateTime<Utc>,
        audit: Option<&AuditLogManager>,
    ) -> Result<(), ReleaseError> {
        let entry = AuditEntry {
            surface: "dev".into(),
            actor_kind: "user".into(),
            actor_id: self.actor.user.to_string(),
            action: DevAppsDelist::ID.into(),
            resource_ref: app.app_id.clone(),
            created_at: now,
            details: AuditDetails::Admin {
                request_id: self.actor.request_id,
                before: json!({"listing": app.listing, "revision": app.revision}),
                after: json!({"listing": response.listing, "revision": response.revision,
                    "reason": payload["reason"], "event_ref": response.event_ref}),
            },
        };
        if let Some(audit) = audit {
            audit.write_in(tx, entry)?;
        } else {
            AuditWriter.write_in(tx, entry)?;
        }
        PostgresOutboxWriter.enqueue(tx, IndexKind::MiniApps, app.id, SearchOp::Upsert)?;
        PostgresOutboxWriter.write_analytics(
            tx,
            NewAnalyticsOutbox {
                event: "ListingChanged".into(),
                ts: now,
                payload: json!({"app_id": app.id, "listing": response.listing}),
                dedup_key: Some(format!("release.delisted:{}", response.event_ref)),
            },
        )?;
        notify_developers(tx, app, LISTING_CHANGED, Uuid::now_v7(), payload, true)?;
        Ok(())
    }
}

/// Takes both active releases offline by changing only their version records.
fn set_active_versions_offline(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
) -> Result<(), ReleaseError> {
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp_version version SET state='offline', revision=revision+1
          WHERE version.tenant_id=$1 AND version.miniapp_id=$2 AND version.state<>'offline' AND EXISTS (
            SELECT 1 FROM mp_release.release release
             WHERE release.tenant_id=$1 AND release.miniapp_id=$2
               AND release.version_id=version.id AND release.state='active'
          )",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .execute(conn)?;
    Ok(())
}

#[derive(QueryableByName)]
struct ListingEvent {
    #[diesel(sql_type = BigInt)]
    id: i64,
}

/// Appends an application-level release event without altering a release slot.
fn record_delisting(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    actor: i64,
    payload: &Value,
) -> Result<ListingEvent, ReleaseError> {
    Ok(diesel::sql_query(
        "INSERT INTO mp_release.release_event (tenant_id,miniapp_id,kind,payload,actor_id)
         VALUES ($1,$2,'delist',$3,$4) RETURNING id",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<Jsonb, _>(payload)
    .bind::<BigInt, _>(actor)
    .get_result(conn)?)
}
