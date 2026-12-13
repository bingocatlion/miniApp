//! Expired proxy objects, serialized against upload and message references.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use diesel::{
    pg::PgConnection,
    sql_types::{BigInt, Bool, Integer, Uuid as SqlUuid},
    OptionalExtension, QueryableByName, RunQueryDsl,
};
use im_protocol::ProtocolResult;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{envelope::EnvelopeStorageError, tenancy};

use super::{catalog_error, storage_unavailable, AttachmentFileHost, ObjectKey, S3Store};

const SWEEP_INTERVAL: Duration = Duration::from_secs(15);
const SWEEP_BUDGET: Duration = Duration::from_secs(5);
const SWEEP_LIMIT: i64 = 16;
// Let any bounded object-store request from an interrupted uploader settle before deletion.
const STORAGE_GRACE_SECONDS: i32 = 30;

#[derive(QueryableByName)]
struct Candidate {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
}

#[derive(QueryableByName)]
struct ExpiredObject {
    #[diesel(sql_type = Bool)]
    direct_stage_pending: bool,
    #[diesel(sql_type = Bool)]
    direct_multipart: bool,
}

impl AttachmentFileHost {
    /// Reclaims one bounded batch of expired, unreferenced proxy objects for a bound host.
    pub fn reclaim_expired(&self, tenant_id: Uuid, app_id: i64) -> ProtocolResult<usize> {
        let deadline = Instant::now() + SWEEP_BUDGET;
        let mut conn = self.pool.get().map_err(|_| storage_unavailable())?;
        let candidates = for_host(&mut conn, tenant_id, app_id, |tx| {
            Ok(diesel::sql_query(
                "SELECT a.id FROM ab_im.im_attachment_objects a
                 WHERE a.tenant_id=$1 AND a.app_id=$2 AND a.upload_request_id IS NOT NULL
                   AND a.stage_expires_at <= statement_timestamp() - $3 * interval '1 second'
                   AND ((a.direct_upload AND NOT a.direct_stage_reclaimed)
                        OR (a.direct_multipart AND NOT a.direct_multipart_stage_reclaimed) OR NOT EXISTS (
                       SELECT 1 FROM ab_im.im_messages m
                       WHERE (m.tenant_id,m.app_id)=(a.tenant_id,a.app_id)
                         AND (m.attachment_id=a.id OR m.forwarded_attachment_id=a.id)
                   ))
                 ORDER BY a.stage_expires_at,a.id LIMIT $4",
            )
            .bind::<SqlUuid, _>(tenant_id)
            .bind::<BigInt, _>(app_id)
            .bind::<Integer, _>(STORAGE_GRACE_SECONDS)
            .bind::<BigInt, _>(SWEEP_LIMIT)
            .load::<Candidate>(tx)?)
        })
        .map_err(catalog_error)?;
        let mut reclaimed = 0;
        let mut failed = false;
        for candidate in candidates {
            if Instant::now() >= deadline {
                break;
            }
            let key = ObjectKey {
                tenant_id,
                app_id,
                id: candidate.id,
            };
            match for_host(&mut conn, tenant_id, app_id, |tx| {
                reclaim_one(tx, &self.store, key)
            }) {
                Ok(removed) => reclaimed += usize::from(removed),
                Err(_) => failed = true,
            }
        }
        tracing::debug!(app_id, reclaimed, failed, "swept expired IM attachments");
        if failed {
            Err(storage_unavailable())
        } else {
            Ok(reclaimed)
        }
    }

    /// Sweeps only gateway-configured hosts and checks for shutdown before each batch.
    pub async fn run_expiry_until_shutdown(
        self: Arc<Self>,
        hosts: BTreeMap<i64, Uuid>,
        mut shutdown: broadcast::Receiver<()>,
    ) {
        let mut timer = tokio::time::interval(SWEEP_INTERVAL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                _ = shutdown.recv() => return,
                _ = timer.tick() => {}
            }
            for (&app_id, &tenant_id) in &hosts {
                let host = self.clone();
                let sweep =
                    tokio::task::spawn_blocking(move || host.reclaim_expired(tenant_id, app_id));
                tokio::select! {
                    biased;
                    _ = shutdown.recv() => return,
                    result = sweep => {
                        if !matches!(result, Ok(Ok(_))) {
                            tracing::warn!(app_id, "IM attachment expiry batch failed");
                        }
                    }
                }
            }
        }
    }
}

/// Pins the database tenant and rejects a scope that differs from the configured host.
fn for_host<T>(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    app_id: i64,
    operation: impl FnOnce(&mut PgConnection) -> Result<T, EnvelopeStorageError>,
) -> Result<T, EnvelopeStorageError> {
    let mismatch = || EnvelopeStorageError::Validation("attachment expiry scope mismatch".into());
    tenancy::run_for_app(
        conn,
        app_id,
        |_| mismatch(),
        |tx, bound_tenant| {
            if bound_tenant != tenant_id {
                return Err(mismatch());
            }
            operation(tx)
        },
    )
}

/// Locks the row, rechecks the current message references and only then deletes its private key.
fn reclaim_one(
    tx: &mut PgConnection,
    store: &S3Store,
    key: ObjectKey,
) -> Result<bool, EnvelopeStorageError> {
    let locked = diesel::sql_query(
        "SELECT ((direct_upload AND NOT direct_stage_reclaimed)
                 OR (direct_multipart AND NOT direct_multipart_stage_reclaimed)) AS direct_stage_pending,
                direct_multipart
         FROM ab_im.im_attachment_objects
         WHERE tenant_id=$1 AND app_id=$2 AND id=$3 AND upload_request_id IS NOT NULL
           AND stage_expires_at <= statement_timestamp() - $4 * interval '1 second'
         FOR UPDATE SKIP LOCKED",
    )
    .bind::<SqlUuid, _>(key.tenant_id)
    .bind::<BigInt, _>(key.app_id)
    .bind::<SqlUuid, _>(key.id)
    .bind::<Integer, _>(STORAGE_GRACE_SECONDS)
    .get_result::<ExpiredObject>(tx)
    .optional()?;
    let Some(locked) = locked else {
        return Ok(false);
    };
    if locked.direct_stage_pending {
        if locked.direct_multipart {
            store.abort_staging_uploads(key).map_err(|_| {
                EnvelopeStorageError::Internal("direct multipart storage abort failed".into())
            })?;
        }
        store.delete_staging(key).map_err(|_| {
            EnvelopeStorageError::Internal("direct staging storage deletion failed".into())
        })?;
    }
    // A new statement takes a fresh snapshot after the exclusive lock. A sender may have
    // committed a reference after the candidate scan, before this transaction acquired the lock.
    let reference = diesel::sql_query(
        "SELECT $3 AS id FROM ab_im.im_messages
         WHERE tenant_id=$1 AND app_id=$2 AND (attachment_id=$3 OR forwarded_attachment_id=$3) LIMIT 1",
    )
    .bind::<SqlUuid, _>(key.tenant_id)
    .bind::<BigInt, _>(key.app_id)
    .bind::<SqlUuid, _>(key.id)
    .get_result::<Candidate>(tx)
    .optional()?;
    if reference.is_some() {
        if locked.direct_stage_pending {
            diesel::sql_query(
                "UPDATE ab_im.im_attachment_objects SET direct_stage_reclaimed=direct_upload,
                        direct_multipart_stage_reclaimed=direct_multipart
                 WHERE tenant_id=$1 AND app_id=$2 AND id=$3",
            )
            .bind::<SqlUuid, _>(key.tenant_id)
            .bind::<BigInt, _>(key.app_id)
            .bind::<SqlUuid, _>(key.id)
            .execute(tx)?;
        }
        return Ok(locked.direct_stage_pending);
    }
    store
        .delete(key)
        .map_err(|_| EnvelopeStorageError::Internal("attachment storage deletion failed".into()))?;
    diesel::sql_query(
        "DELETE FROM ab_im.im_attachment_objects WHERE tenant_id=$1 AND app_id=$2 AND id=$3",
    )
    .bind::<SqlUuid, _>(key.tenant_id)
    .bind::<BigInt, _>(key.app_id)
    .bind::<SqlUuid, _>(key.id)
    .execute(tx)?;
    Ok(true)
}
