//! Durable first-dispatch intents for canonical offline private messages.

use diesel::sql_types::{BigInt, Uuid as SqlUuid};
use diesel::{PgConnection, RunQueryDsl};
use std::time::Instant;
use uuid::Uuid;

/// Inserts a recipient position within the same transaction as its message.
pub(crate) fn enqueue(
    tx: &mut PgConnection,
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
    pts: i64,
) -> Result<(), diesel::result::Error> {
    let started = tracing::enabled!(target: "mp_im::gateway_telemetry", tracing::Level::DEBUG)
        .then(Instant::now);
    diesel::sql_query(
        "INSERT INTO ab_im.im_offline_push_intents (tenant_id, app_id, user_id, pts)
         VALUES ($1, $2, $3, $4)",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<BigInt, _>(app_id)
    .bind::<BigInt, _>(user_id)
    .bind::<BigInt, _>(pts)
    .execute(tx)?;
    if let Some(started) = started {
        tracing::debug!(
            target: "mp_im::gateway_telemetry",
            offline_dispatch_enqueue_us = started.elapsed().as_secs_f64() * 1_000_000.0,
            "IM offline dispatch intent inserted"
        );
    }
    Ok(())
}

pub(crate) mod worker {
    use super::*;
    use crate::envelope::rpc::PgPool;
    use crate::push::endpoint_contract::EndpointStoreError;
    use crate::tenancy::run_for_tenant;
    use diesel::sql_types::{Array, Text};

    /// An offline message leased to one gateway, with durable endpoint completions.
    #[derive(diesel::QueryableByName)]
    pub(crate) struct Intent {
        #[diesel(sql_type = SqlUuid)]
        tenant_id: Uuid,
        #[diesel(sql_type = BigInt)]
        pub(crate) app_id: i64,
        #[diesel(sql_type = BigInt)]
        pub(crate) user_id: i64,
        #[diesel(sql_type = BigInt)]
        pub(crate) pts: i64,
        #[diesel(sql_type = SqlUuid)]
        claim_id: Uuid,
        #[diesel(sql_type = Array<Text>)]
        pub(crate) settled_endpoints: Vec<String>,
    }

    /// Leases a bounded batch for one configured host. Expired leases become eligible again.
    #[cfg(feature = "gateway-bin")]
    pub(crate) async fn claim(
        pool: PgPool,
        tenant_id: Uuid,
        app_id: i64,
        limit: i64,
    ) -> Result<Vec<Intent>, EndpointStoreError> {
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            run_for_tenant(&mut conn, tenant_id, |tx| {
                diesel::sql_query(
                    "WITH ready AS (
                         SELECT tenant_id, app_id, user_id, pts
                           FROM ab_im.im_offline_push_intents
                          WHERE tenant_id = $1 AND app_id = $2 AND next_attempt_at <= now()
                          ORDER BY next_attempt_at, user_id, pts
                          LIMIT $3 FOR UPDATE SKIP LOCKED
                     )
                     UPDATE ab_im.im_offline_push_intents intent
                        SET claim_id = $4, next_attempt_at = now() + interval '60 seconds'
                       FROM ready
                      WHERE (intent.tenant_id, intent.app_id, intent.user_id, intent.pts) =
                            (ready.tenant_id, ready.app_id, ready.user_id, ready.pts)
                      RETURNING intent.tenant_id, intent.app_id, intent.user_id, intent.pts,
                                intent.claim_id, intent.settled_endpoints",
                )
                .bind::<SqlUuid, _>(tenant_id)
                .bind::<BigInt, _>(app_id)
                .bind::<BigInt, _>(limit)
                .bind::<SqlUuid, _>(Uuid::new_v4())
                .load(tx)
                .map_err(EndpointStoreError::from)
            })
        })
        .await
        .map_err(|_| EndpointStoreError::Internal("offline intent claim task unavailable".into()))?
    }

    /// Checkpoints a completed endpoint only while this gateway still owns the lease.
    pub(crate) async fn settle_endpoint(
        pool: PgPool,
        intent: &Intent,
        endpoint: String,
    ) -> Result<bool, EndpointStoreError> {
        let Intent {
            tenant_id,
            app_id,
            user_id,
            pts,
            claim_id,
            ..
        } = *intent;
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            run_for_tenant(&mut conn, tenant_id, |tx| {
                diesel::sql_query(
                    "UPDATE ab_im.im_offline_push_intents
                        SET settled_endpoints = array_append(settled_endpoints, $6)
                      WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3 AND pts=$4
                        AND claim_id=$5 AND next_attempt_at>now()",
                )
                .bind::<SqlUuid, _>(tenant_id)
                .bind::<BigInt, _>(app_id)
                .bind::<BigInt, _>(user_id)
                .bind::<BigInt, _>(pts)
                .bind::<SqlUuid, _>(claim_id)
                .bind::<Text, _>(endpoint)
                .execute(tx)
                .map(|affected| affected == 1)
                .map_err(EndpointStoreError::from)
            })
        })
        .await
        .map_err(|_| {
            EndpointStoreError::Internal("offline endpoint settlement task unavailable".into())
        })?
    }

    /// Settles only the current claim, delaying work if routing or outcome persistence failed.
    #[cfg(feature = "gateway-bin")]
    pub(crate) async fn settle(
        pool: PgPool,
        intent: Intent,
        dispatched: bool,
    ) -> Result<(), EndpointStoreError> {
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            run_for_tenant(&mut conn, intent.tenant_id, |tx| {
                let statement = if dispatched {
                    "DELETE FROM ab_im.im_offline_push_intents
                     WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3 AND pts=$4 AND claim_id=$5"
                } else {
                    "UPDATE ab_im.im_offline_push_intents
                        SET claim_id=NULL, next_attempt_at=now() + interval '5 seconds'
                      WHERE tenant_id=$1 AND app_id=$2 AND user_id=$3 AND pts=$4 AND claim_id=$5"
                };
                diesel::sql_query(statement)
                    .bind::<SqlUuid, _>(intent.tenant_id)
                    .bind::<BigInt, _>(intent.app_id)
                    .bind::<BigInt, _>(intent.user_id)
                    .bind::<BigInt, _>(intent.pts)
                    .bind::<SqlUuid, _>(intent.claim_id)
                    .execute(tx)?;
                Ok(())
            })
        })
        .await
        .map_err(|_| {
            EndpointStoreError::Internal("offline intent settlement task unavailable".into())
        })?
    }
}
