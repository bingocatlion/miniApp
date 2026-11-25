//! Bounded cleanup of P2P peers whose platform device keys were revoked.

use crate::{
    db::DbPool,
    repository::{diesel_impl::TenantTx, RepositoryError},
    worker::{Worker, WorkerCtx, WorkerError, DEFAULT_BATCH_LIMIT},
};
use async_trait::async_trait;
use diesel::{sql_query, sql_types::BigInt, QueryableByName, RunQueryDsl};
use im_protocol::protocol::{
    uk_update, uk_updates, P2pDevicePeer, UkUpdate, UkUpdates, UpdateP2pPeerExpiredCtor,
    UpdateShortCtor,
};
use std::time::Duration;

/// Maximum events loaded per app in one poll.
pub(crate) const DELIVERY_BATCH_LIMIT: usize = 256;

#[derive(QueryableByName)]
struct RemovedPeers {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// A recent host-scoped peer invalidation persisted with the deletion.
#[derive(QueryableByName)]
pub struct P2pPeerRevocationEvent {
    #[diesel(sql_type = BigInt)]
    pub id: i64,
    #[diesel(sql_type = BigInt)]
    pub app_id: i64,
    #[diesel(sql_type = BigInt)]
    pub account_id: i64,
    #[diesel(sql_type = BigInt)]
    pub device_id: i64,
    #[diesel(sql_type = BigInt)]
    pub date: i64,
}

impl P2pPeerRevocationEvent {
    /// Creates the SDK's existing peer expiry event without including endpoint credentials.
    pub fn update_for(&self, recipient_account: i64) -> UkUpdates {
        UkUpdates {
            kind: Some(uk_updates::Kind::UpdateShort(UpdateShortCtor {
                date: i32::try_from(self.date).unwrap_or(i32::MAX),
                update: Some(UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pPeerExpired(
                        UpdateP2pPeerExpiredCtor {
                            peer: Some(P2pDevicePeer {
                                app_id: self.app_id,
                                account_id: self.account_id,
                                device_id: self.device_id,
                                same_user: self.account_id == recipient_account,
                                ..Default::default()
                            }),
                            date: self.date,
                            reason: "device_revoked".into(),
                        },
                    )),
                }),
            })),
        }
    }
}

/// Reads a bounded, sequenced batch for one app using that app's current tenant mapping.
pub async fn recent_revocations_for_app(
    pool: &DbPool,
    app_id: i64,
    after_id: i64,
) -> Result<Vec<P2pPeerRevocationEvent>, RepositoryError> {
    let pool = pool.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        TenantTx::run_for_app(&mut conn, app_id, |conn, tenant_id| {
            Ok(sql_query(
                "SELECT id, app_id, account_id, device_id, floor(extract(epoch FROM created_at))::bigint AS date
                 FROM ab_im.p2p_peer_revocation_events
                 WHERE app_id = $1 AND tenant_id = $2 AND id > $3
                   AND created_at >= now() - interval '5 minutes'
                 ORDER BY id LIMIT $4",
            )
            .bind::<BigInt, _>(app_id)
            .bind::<diesel::sql_types::Uuid, _>(tenant_id)
            .bind::<BigInt, _>(after_id)
            .bind::<BigInt, _>(DELIVERY_BATCH_LIMIT as i64)
            .load(conn)?)
        })
    })
    .await
    .map_err(|_| RepositoryError::Internal("peer revocation reader failed".into()))?
}

/// Removes revoked device peers under a fenced IM worker lease.
pub struct P2pPeerRevocationWorker;

#[async_trait]
impl Worker for P2pPeerRevocationWorker {
    /// Identifies the fleet-wide revocation cleanup lease.
    fn name(&self) -> &'static str {
        "p2p_peer_revocation"
    }

    /// Switches to the existing cross-tenant IM worker role for deletion.
    fn domain(&self) -> &'static str {
        "ab_im"
    }

    /// Checks for revoked device keys twice per 60-second discovery window.
    fn interval(&self) -> Duration {
        Duration::from_secs(30)
    }

    /// Deletes a bounded batch linked to revoked keys in the same tenant and host.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        let removed = ctx
            .tx_blocking(|conn| {
                let result = sql_query("SELECT mp_im.purge_revoked_p2p_peers($1) AS count")
                    .bind::<BigInt, _>(DEFAULT_BATCH_LIMIT as i64)
                    .get_result::<RemovedPeers>(conn)?;
                Ok(result.count as usize)
            })
            .await?;
        tracing::debug!(worker = ctx.name, removed, "revoked P2P peers cleaned");
        Ok(removed)
    }
}
