//! Organization-authorized listing changes and their transactional effects.

use mp_contract::{DevAppsDelist, DevAppsDelistResponse, DevAppsRelist, DevAppsRelistResponse};

use super::*;

const LISTING_CHANGED: &str = "app.listing_changed";

/// The organization-level transition allowed by the developer API.
#[derive(Clone, Copy)]
pub(crate) enum ListingAction {
    Delist,
    Relist,
}

impl ListingAction {
    /// Returns the expected state, resulting state, event kind and catalog action.
    fn transition(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Delist => ("listed", "delisted", "delist", DevAppsDelist::ID),
            Self::Relist => ("delisted", "listed", "relist", DevAppsRelist::ID),
        }
    }
}

/// A developer's change to the visibility of their own mini-app.
pub(crate) struct ChangeListing {
    pub action: ListingAction,
    pub actor: ReleaseActor,
    pub app_ref: String,
    pub reason: String,
    pub replay: Option<IdempotencyCtx>,
}

/// Common acknowledgement fields produced by either visibility transition.
pub(crate) struct ListingResponse {
    pub listing: String,
    pub revision: i64,
    pub event_ref: String,
}

impl From<ListingResponse> for DevAppsDelistResponse {
    /// Converts the recorded transaction to the delist API response.
    fn from(value: ListingResponse) -> Self {
        Self {
            listing: value.listing,
            revision: value.revision,
            event_ref: value.event_ref,
        }
    }
}

impl From<ListingResponse> for DevAppsRelistResponse {
    /// Converts the recorded transaction to the relist API response.
    fn from(value: ListingResponse) -> Self {
        Self {
            listing: value.listing,
            revision: value.revision,
            event_ref: value.event_ref,
        }
    }
}

impl ChangeListing {
    /// Records a visibility event and updates only active versions, preserving release slots.
    pub(crate) fn commit<T: From<ListingResponse> + serde::Serialize>(
        &self,
        conn: &mut PgConnection,
        audit: Option<&AuditLogManager>,
    ) -> Result<TxOutcome<(Uuid, T)>, ReleaseError> {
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
            let (expected, next, kind, _) = self.action.transition();
            if app.listing != expected {
                return Err(JsonApiError::new(ErrorCode::ReleaseGateFailed)
                    .with_details(json!({
                        "gates": [{"gate": "listing_allowed", "detail": "listing does not allow the requested transition"}],
                        "listing": app.listing,
                    }))
                    .into());
            }

            update_active_versions(conn, tenant, app.id, next)?;
            let update = self.update_listing(conn, app.id, reason)?;
            let now = Utc::now();
            let payload =
                json!({"app_id": app.app_id, "listing": update.listing, "reason": reason});
            let event =
                record_listing_event(conn, tenant, app.id, self.actor.user, kind, &payload)?;
            let event_ref = event.id.to_string();
            let response = ListingResponse {
                listing: update.listing,
                revision: update.revision,
                event_ref,
            };
            let mut tx = TenantTxConn::new(conn, tenant);
            self.write_listing_effects(&mut tx, &app, &response, &payload, now, audit)?;
            tracing::debug!(tenant_id = %tenant, app_id = %app.id, listing = %response.listing,
                revision = response.revision, "mini-app listing changed");
            let response = T::from(response);
            save_response(conn, self.replay.as_ref(), &response, now)?;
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
        let (expected, next, _, _) = self.action.transition();
        diesel::sql_query(
            "UPDATE mp_miniapp.miniapp app SET listing=$5,listing_reason=CASE WHEN $5='delisted' THEN $4 END,revision=revision+1
             WHERE app.tenant_id=$1 AND app.id=$2 AND app.listing=$6 AND EXISTS (
                SELECT 1 FROM mp_developer.developer_member member
                 WHERE member.org_id=app.org_id AND member.user_id=$3
                   AND member.state='active' AND member.role IN ('owner','admin')
             ) RETURNING revision,listing",
        )
        .bind::<SqlUuid, _>(self.actor.tenant)
        .bind::<SqlUuid, _>(app)
        .bind::<BigInt, _>(self.actor.user)
        .bind::<Text, _>(reason)
        .bind::<Text, _>(next)
        .bind::<Text, _>(expected)
        .get_result::<AppUpdate>(conn)
        .optional()?
        .ok_or_else(|| JsonApiError::new(ErrorCode::PermissionDenied).into())
    }

    /// Records the audit, search, analytics and notification effects under the same tenant transaction.
    fn write_listing_effects(
        &self,
        tx: &mut TenantTxConn<'_>,
        app: &AuthorizedApp,
        response: &ListingResponse,
        payload: &Value,
        now: DateTime<Utc>,
        audit: Option<&AuditLogManager>,
    ) -> Result<(), ReleaseError> {
        let entry = AuditEntry {
            surface: "dev".into(),
            actor_kind: "user".into(),
            actor_id: self.actor.user.to_string(),
            action: self.action.transition().3.into(),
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
                dedup_key: Some(format!("release.listing:{}", response.event_ref)),
            },
        )?;
        notify_developers(tx, app, LISTING_CHANGED, Uuid::now_v7(), payload, true)?;
        Ok(())
    }
}

/// Updates each active version to its distribution state, preserving the release identity.
fn update_active_versions(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    next: &str,
) -> Result<(), ReleaseError> {
    diesel::sql_query(
        "UPDATE mp_miniapp.miniapp_version v SET revision=revision+1,
             state=CASE WHEN $3='delisted' THEN 'offline' WHEN r.slot='stable' THEN 'online' ELSE 'gray' END
           FROM mp_release.release r
          WHERE v.tenant_id=$1 AND v.miniapp_id=$2 AND r.tenant_id=$1 AND r.miniapp_id=$2
            AND r.version_id=v.id AND r.state='active'
            AND v.state IS DISTINCT FROM CASE WHEN $3='delisted' THEN 'offline' WHEN r.slot='stable' THEN 'online' ELSE 'gray' END",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<Text, _>(next)
    .execute(conn)?;
    Ok(())
}

#[derive(QueryableByName)]
struct ListingEvent {
    #[diesel(sql_type = BigInt)]
    id: i64,
}

/// Appends an application-level release event without altering a release slot.
fn record_listing_event(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    actor: i64,
    kind: &str,
    payload: &Value,
) -> Result<ListingEvent, ReleaseError> {
    Ok(diesel::sql_query(
        "INSERT INTO mp_release.release_event (tenant_id,miniapp_id,kind,payload,actor_id)
         VALUES ($1,$2,$3,$4,$5) RETURNING id",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<Text, _>(kind)
    .bind::<Jsonb, _>(payload)
    .bind::<BigInt, _>(actor)
    .get_result(conn)?)
}
