//! Validation and transactional publication of distribution events.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use diesel::{
    sql_types::{Array, Jsonb, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use mp_contract::{DistEventsBatchRequest, DistEventsBatchRequestEvents};
use mp_kernel::ids::PublicIdKind;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    analytics::dist_event_metadata,
    outbox::{NewAnalyticsOutbox, OutboxWriter, PostgresOutboxWriter},
    repository::{
        diesel_impl::{device_key::DeviceScope, TenantTx},
        RepositoryError,
    },
};

#[derive(QueryableByName)]
struct MiniAppId {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

struct Candidate<'a> {
    app_id: Uuid,
    name: &'static str,
    ts: DateTime<Utc>,
    event: &'a DistEventsBatchRequestEvents,
}

impl<'a> Candidate<'a> {
    /// Accepts supported event types, canonical app IDs and in-range SDK timestamps.
    fn parse(event: &'a DistEventsBatchRequestEvents, now: DateTime<Utc>) -> Option<Self> {
        let name = match event.r#type.as_str() {
            "launch" => "MiniAppLaunch",
            "update_check" => "UpdateCheck",
            "update_downloaded" => "UpdateDownloaded",
            "update_applied" => "UpdateApplied",
            "update_failed" => "UpdateFailed",
            _ => return None,
        };
        let app_id = PublicIdKind::MiniApp
            .decode(&event.app_id)
            .map(Uuid::from_u128)?;
        let ts = DateTime::parse_from_rfc3339(&event.ts)
            .ok()?
            .with_timezone(&Utc);
        if ts < now - Duration::days(7) || ts > now + Duration::minutes(5) || event.version_code < 0
        {
            return None;
        }
        Some(Self {
            app_id,
            name,
            ts,
            event,
        })
    }

    /// Builds a bounded analytics intent with a stable retry key and no raw device identifier.
    fn into_intent(
        self,
        host: Uuid,
        device: [u8; 32],
        batch: &DistEventsBatchRequest,
    ) -> NewAnalyticsOutbox {
        let mut payload = dist_event_metadata(
            &self.event.scene,
            &self.event.locale,
            &batch.sdk,
            &batch.dimina,
            &batch.os,
        );
        payload["app_id"] = json!(self.app_id);
        payload["host_app_id"] = json!(host);
        payload["version_code"] = json!(self.event.version_code);
        payload["device_hash"] = json!(hex::encode(device));
        if matches!(
            self.name,
            "UpdateDownloaded" | "UpdateApplied" | "UpdateFailed"
        ) {
            payload["target_version_code"] = json!(self.event.version_code);
        }
        if self.name == "UpdateFailed" {
            let reason = match self.event.reason.as_deref() {
                Some(reason @ ("network" | "sha_mismatch" | "unzip" | "disk")) => reason,
                _ => "other",
            };
            payload["reason"] = json!(reason);
        }
        let mut digest = Sha256::new();
        digest.update(host.as_bytes());
        digest.update(device);
        if let Some(reference) = self
            .event
            .event_id
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            digest.update(reference.as_bytes());
        } else {
            digest.update(self.event.r#type.as_bytes());
            digest.update(self.app_id.as_bytes());
            digest.update(self.ts.timestamp_millis().to_be_bytes());
        }
        NewAnalyticsOutbox {
            event: self.name.into(),
            ts: self.ts,
            payload,
            dedup_key: Some(hex::encode(digest.finalize())),
        }
    }
}

/// Resolves application ownership and writes the receipt batch with its outbox intents atomically.
pub(crate) fn write_batch(
    connection: &mut PgConnection,
    scope: DeviceScope,
    device: [u8; 32],
    now: DateTime<Utc>,
    batch: DistEventsBatchRequest,
) -> Result<(usize, usize), RepositoryError> {
    let mut receipt = serde_json::to_value(&batch)
        .map_err(|_| RepositoryError::Serialization("distribution event batch".into()))?;
    receipt["device"] = json!(hex::encode(device));
    let candidates: Vec<_> = batch
        .events
        .iter()
        .filter_map(|event| Candidate::parse(event, now))
        .collect();
    let app_ids: Vec<_> = candidates.iter().map(|event| event.app_id).collect();
    let writer = PostgresOutboxWriter;
    TenantTx::run_outbox(connection, scope.tenant_id, |tx| {
        let apps: HashSet<_> = diesel::sql_query(
            "SELECT id FROM mp_miniapp.miniapp WHERE tenant_id = $1 AND id = ANY($2)",
        )
        .bind::<SqlUuid, _>(tx.tenant_id())
        .bind::<Array<SqlUuid>, _>(&app_ids)
        .load::<MiniAppId>(tx.connection())?
        .into_iter()
        .map(|app| app.id)
        .collect();
        let mut accepted = 0;
        for candidate in candidates {
            if apps.contains(&candidate.app_id) {
                writer.write_analytics(
                    tx,
                    candidate.into_intent(scope.host_app_id, device, &batch),
                )?;
                accepted += 1;
            }
        }
        diesel::sql_query(
            "INSERT INTO mp_dist.sdk_event_inbox (tenant_id, host_app_id, batch, received_at, processed_at)
             VALUES ($1, $2, $3, $4, $4)",
        )
        .bind::<SqlUuid, _>(tx.tenant_id())
        .bind::<SqlUuid, _>(scope.host_app_id)
        .bind::<Jsonb, _>(receipt)
        .bind::<Timestamptz, _>(now)
        .execute(tx.connection())?;
        let dropped = batch.events.len() - accepted;
        tracing::debug!(accepted, dropped, "recorded distribution event batch");
        Ok((accepted, dropped))
    })
}
